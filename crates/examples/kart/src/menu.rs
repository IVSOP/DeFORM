use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use bevy::prelude::*;
use bevy_egui::{EguiContexts, egui};
use bevy_egui_notify::EguiToasts;
use deform_core::{
    Pubkey,
    accounts::{
        DeformAccount,
        lobby::{Lobby, LobbyState, Network, Web2Server},
    },
    game_program_client::{GameProgramClient, ReadyArgs},
};
use deform_quic::netem::FakeNetwork;
use egui_probe::Probe;
use kart::{
    logic::KartGame,
    solana::anchor_client::{GAME_PROGRAM, KartAnchorClient},
};
use solana_rpc_client::rpc_client::RpcClient;
use solana_sdk::{
    message::Message,
    signature::{Keypair, read_keypair_file},
    signer::Signer,
    transaction::Transaction,
};

use crate::client::{Session, Snapshot, start_offline, start_online};

#[derive(Resource)]
pub struct MenuState {
    wallet_path: String,
    wallets: Vec<String>,
    keypair: Option<Arc<Keypair>>,
    rpc_url: String,
    rpc_client: Option<Arc<RpcClient>>,
    selected_preset_idx: usize,
    fake_network: Option<FakeNetwork>,
    server_kind: Web2Server,
    server_addr: String,
    lobby_id: String,
    lobby: Option<Lobby<KartGame>>,
    skip_cert_verify: bool,
    message: String,
}

pub fn server_address(kind: &Web2Server) -> String {
    match kind {
        Web2Server::Localhost => "127.0.0.1:4433".into(),
        Web2Server::Remote => std::env::var("KART_SERVER_ADDR")
            .ok()
            .or_else(|| {
                std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/server.addr")).ok()
            })
            .unwrap_or_default()
            .trim()
            .to_string(),
    }
}

const NETWORK_PRESETS: &[(&str, &str)] = &[
    ("Localhost", "http://127.0.0.1:8899"),
    ("Devnet", "https://api.devnet.solana.com"),
    ("Mainnet", "https://api.mainnet-beta.solana.com"),
];

fn keypair_label(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "(none)".into())
}

impl MenuState {
    pub fn new(wallet: Option<PathBuf>) -> Self {
        let preload_wallet = wallet.is_some();
        let mut state = Self {
            wallet_path: wallet
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            wallets: Vec::new(),
            keypair: None,
            rpc_url: std::env::var("RPC_URL").unwrap_or_else(|_| "http://127.0.0.1:8899".into()),
            rpc_client: None,
            selected_preset_idx: 0,
            fake_network: None,
            server_kind: Web2Server::Localhost,
            server_addr: server_address(&Web2Server::Localhost),
            lobby_id: "0".into(),
            lobby: None,
            skip_cert_verify: true,
            message: String::new(),
        };
        state.selected_preset_idx = NETWORK_PRESETS
            .iter()
            .position(|(_, url)| *url == state.rpc_url)
            .unwrap_or(NETWORK_PRESETS.len());
        state.refresh_wallets();
        if state.wallet_path.is_empty() {
            state.wallet_path = state.wallets.first().cloned().unwrap_or_default();
        }
        if preload_wallet {
            if let Err(error) = state.load_wallet() {
                state.message = error.to_string();
            }
        }
        state
    }
    fn refresh_wallets(&mut self) {
        self.wallets = std::fs::read_dir(".")
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|e| e == "json"))
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        self.wallets.sort();
    }
    fn load_wallet(&mut self) -> anyhow::Result<()> {
        self.keypair = Some(Arc::new(
            read_keypair_file(&self.wallet_path)
                .map_err(|error| anyhow::anyhow!("Cannot load wallet: {error}"))?,
        ));
        Ok(())
    }
    fn connect_rpc(&mut self) {
        // Local Surfpool need not wait ~32 slots for finalization before every
        // menu action. Public clusters retain finalized commitment.
        let local = self.rpc_url.starts_with("http://127.0.0.1:")
            || self.rpc_url.starts_with("http://localhost:");
        self.rpc_client = Some(Arc::new(RpcClient::new_with_timeout_and_commitment(
            self.rpc_url.trim(),
            Duration::from_secs(5),
            if local { "processed" } else { "finalized" }
                .parse()
                .expect("valid commitment"),
        )));
        self.lobby = None;
    }
    fn rpc(&self) -> anyhow::Result<&RpcClient> {
        self.rpc_client
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("Connect to a cluster first"))
    }
    fn id(&self) -> anyhow::Result<u64> {
        Ok(self.lobby_id.trim().parse()?)
    }
    fn read_lobby(&mut self) -> anyhow::Result<()> {
        let (pda, _) = Lobby::<KartGame>::find_program_address(self.id()?, &GAME_PROGRAM);
        let data = self.rpc()?.get_account_data(&pda)?;
        let DeformAccount::Lobby(lobby) = DeformAccount::from_bytes(&data)? else {
            anyhow::bail!("Account is not a lobby");
        };
        anyhow::ensure!(
            matches!(lobby.metadata.network, Network::Web2(_)),
            "Kart supports QUIC lobbies; this lobby selects FOC"
        );
        if let Network::Web2(kind) = &lobby.metadata.network {
            if self.server_kind != *kind {
                self.server_addr = server_address(kind);
            }
            self.server_kind = kind.clone();
        }
        self.lobby = Some(lobby);
        Ok(())
    }
    fn transact(&self, action: &str) -> anyhow::Result<()> {
        let keypair = self
            .keypair
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Load a wallet first"))?;
        let user = Pubkey::new_from_array(keypair.pubkey().to_bytes());
        let id = self.id()?;
        let (pda, _) = Lobby::<KartGame>::find_program_address(id, &GAME_PROGRAM);
        let program = KartAnchorClient;
        let ix = match action {
            "Create" => {
                program.create_lobby_ix(user, pda, id, Network::Web2(self.server_kind.clone()))?
            }
            "Join" => program.join_lobby_ix(user, pda, id)?,
            "Ready" => program.ready_ix(ReadyArgs::Web2 {
                user,
                lobby: pda,
                id,
            })?,
            _ => anyhow::bail!("Unknown lobby action"),
        };
        let rpc = self.rpc()?;
        let message = Message::new(&[ix], Some(&keypair.pubkey()));
        let transaction =
            Transaction::new(&[keypair.as_ref()], message, rpc.get_latest_blockhash()?);
        rpc.send_and_confirm_transaction(&transaction)?;
        Ok(())
    }
}

pub fn draw(
    mut contexts: EguiContexts,
    mut menu: ResMut<MenuState>,
    mut session: ResMut<Session>,
    mut snapshot: ResMut<Snapshot>,
    mut toasts: ResMut<EguiToasts>,
) -> Result {
    if !session.menu_open {
        return Ok(());
    }
    if !menu.message.is_empty() {
        toasts.0.error(std::mem::take(&mut menu.message));
    }
    let ctx = contexts.ctx_mut()?;
    let content_height = (ctx.viewport_rect().height() - 64.0).max(80.0);
    egui::Window::new("Kart").show(ctx, |ui| {
        egui::ScrollArea::vertical()
            .max_height(content_height)
            .show(ui, |ui| {
                if cfg!(feature = "metrics") {
                    ui.colored_label(egui::Color32::LIGHT_GREEN, "Metrics enabled");
                } else {
                    ui.colored_label(egui::Color32::GRAY, "Metrics disabled");
                }
                ui.checkbox(&mut session.autopilot, "bot")
                    .on_hover_text("Drive and use items automatically");
                ui.add_space(6.0);
                ui.heading("Kart");
                ui.label("WASD / arrows to drive, Space to drift, E to use an item.");
                ui.label("R resets, C changes camera, B toggles bot, Escape returns to the menu.");
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label("Racers:");
                    ui.add(egui::DragValue::new(&mut session.racers).range(1..=8));
                });
                if ui.button("Play Offline (vs bots)").clicked() {
                    if let Err(error) = start_offline(&mut session, &mut snapshot) {
                        toasts.0.error(format!("Offline error: {error}"));
                    }
                }

                ui.separator();
                ui.heading("Solana");
                ui.horizontal(|ui| {
                    ui.label("Keypair:");
                    egui::ComboBox::from_id_salt("keypair_select")
                        .selected_text(keypair_label(&menu.wallet_path))
                        .show_ui(ui, |ui| {
                            for wallet in menu.wallets.clone() {
                                ui.selectable_value(
                                    &mut menu.wallet_path,
                                    wallet.clone(),
                                    keypair_label(&wallet),
                                );
                            }
                        });
                    if ui.button("Refresh").clicked() {
                        menu.refresh_wallets();
                    }
                    if ui.button("Load").clicked() {
                        match menu.load_wallet() {
                            Ok(()) => {
                                toasts.0.info(format!(
                                    "Loaded: {}",
                                    menu.keypair.as_ref().unwrap().pubkey()
                                ));
                            }
                            Err(error) => {
                                toasts.0.error(format!("Failed to load keypair: {error}"));
                            }
                        }
                    }
                });
                ui.collapsing("Keypair path", |ui| {
                    ui.text_edit_singleline(&mut menu.wallet_path);
                });
                if let Some(keypair) = menu.keypair.clone() {
                    ui.label(format!("Pubkey: {}", keypair.pubkey()));
                    if menu.rpc_client.is_some() && ui.button("Airdrop 10 SOL").clicked() {
                        match menu
                            .rpc()
                            .unwrap()
                            .request_airdrop(&keypair.pubkey(), 10_000_000_000)
                        {
                            Ok(signature) => {
                                toasts.0.info(format!("Airdrop requested: {signature}"));
                            }
                            Err(error) => {
                                toasts.0.error(format!("Airdrop failed: {error}"));
                            }
                        }
                    }
                }

                ui.horizontal(|ui| {
                    ui.label("Cluster:");
                    let previous = menu.selected_preset_idx;
                    let name = NETWORK_PRESETS
                        .get(previous)
                        .map_or("Custom", |preset| preset.0);
                    egui::ComboBox::from_id_salt("network_select")
                        .selected_text(name)
                        .show_ui(ui, |ui| {
                            for (index, (name, _)) in NETWORK_PRESETS.iter().enumerate() {
                                ui.selectable_value(&mut menu.selected_preset_idx, index, *name);
                            }
                            ui.selectable_value(
                                &mut menu.selected_preset_idx,
                                NETWORK_PRESETS.len(),
                                "Custom",
                            );
                        });
                    if menu.selected_preset_idx != previous {
                        if let Some((_, url)) = NETWORK_PRESETS.get(menu.selected_preset_idx) {
                            menu.rpc_url = (*url).into();
                        }
                        menu.rpc_client = None;
                        menu.lobby = None;
                    }
                    if ui.button("Connect").clicked() {
                        menu.connect_rpc();
                        toasts.0.info(format!("Connected to {}", menu.rpc_url));
                    }
                });
                if menu.selected_preset_idx == NETWORK_PRESETS.len() {
                    ui.horizontal(|ui| {
                        ui.label("RPC URL:");
                        if ui.text_edit_singleline(&mut menu.rpc_url).changed() {
                            menu.rpc_client = None;
                            menu.lobby = None;
                        }
                    });
                }
                if menu.rpc_client.is_some() {
                    ui.label(format!("RPC: {}", menu.rpc_url));
                }

                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Network:");
                    ui.label("Web2 (QUIC)");
                });
                ui.horizontal(|ui| {
                    ui.label("Web2 server:");
                    let previous = menu.server_kind.clone();
                    egui::ComboBox::from_id_salt("kart_server")
                        .selected_text(format!("{:?}", menu.server_kind))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut menu.server_kind,
                                Web2Server::Localhost,
                                "Localhost",
                            );
                            ui.selectable_value(
                                &mut menu.server_kind,
                                Web2Server::Remote,
                                "Remote",
                            );
                        });
                    if menu.server_kind != previous {
                        menu.server_addr = server_address(&menu.server_kind);
                    }
                });
                Probe::new(&mut menu.fake_network)
                    .with_header("Fake network")
                    .show(ui);

                ui.separator();
                ui.heading("Lobby");
                ui.horizontal(|ui| {
                    ui.label("Lobby ID:");
                    if ui
                        .add(egui::TextEdit::singleline(&mut menu.lobby_id).desired_width(120.0))
                        .changed()
                    {
                        menu.lobby = None;
                    }
                });
                let has_all = menu.keypair.is_some() && menu.rpc_client.is_some();
                if has_all {
                    if let Ok(id) = menu.id() {
                        let (pda, _) = Lobby::<KartGame>::find_program_address(id, &GAME_PROGRAM);
                        ui.label(format!("Lobby PDA: {pda}"));
                    }
                    ui.horizontal(|ui| {
                        for (label, action) in [
                            ("Create Lobby", "Create"),
                            ("Join Lobby", "Join"),
                            ("Ready", "Ready"),
                        ] {
                            if ui.button(label).clicked() {
                                match menu.transact(action) {
                                    Ok(()) => {
                                        toasts.0.info(format!("{action} confirmed"));
                                        if let Err(error) = menu.read_lobby() {
                                            toasts.0.error(format!("Read lobby failed: {error}"));
                                        }
                                    }
                                    Err(error) => {
                                        toasts.0.error(format!("{action} failed: {error}"));
                                    }
                                }
                            }
                        }
                    });
                    if ui.button("Read Lobby").clicked() {
                        match menu.read_lobby() {
                            Ok(()) => {
                                toasts.0.info("Lobby loaded");
                            }
                            Err(error) => {
                                toasts.0.error(format!("Read failed: {error}"));
                            }
                        }
                    }
                    if let Some(lobby) = &menu.lobby {
                        ui.label(format!("Creator: {}", lobby.metadata.creator));
                        match &lobby.state {
                            LobbyState::NotStarted(waiting) => {
                                ui.label(format!("Players: {}", waiting.player_status.len()));
                                for (player, status) in &waiting.player_status {
                                    ui.label(format!(
                                        "  {}...: {status}",
                                        &player.to_string()[..8]
                                    ));
                                }
                            }
                            LobbyState::Ongoing(_) => {
                                ui.label("Race in progress");
                            }
                            LobbyState::Finished(_) => {
                                ui.label("Match over; choose another lobby ID");
                            }
                        }
                    }

                    ui.separator();
                    ui.heading("Server");
                    ui.horizontal(|ui| {
                        ui.label("Address:");
                        ui.text_edit_singleline(&mut menu.server_addr);
                    });
                    ui.checkbox(&mut menu.skip_cert_verify, "Skip TLS verification (dev)");
                    if menu.lobby.is_some() {
                        if ui.button("Play Online (web2)").clicked() {
                            let result = (|| -> anyhow::Result<()> {
                                menu.read_lobby()?;
                                let lobby = menu.lobby.clone().unwrap();
                                let player = Pubkey::new_from_array(
                                    menu.keypair.as_ref().unwrap().pubkey().to_bytes(),
                                );
                                start_online(
                                    &mut session,
                                    &mut snapshot,
                                    lobby,
                                    player,
                                    menu.server_addr.trim(),
                                    menu.skip_cert_verify,
                                    menu.fake_network,
                                )
                            })();
                            if let Err(error) = result {
                                toasts.0.error(format!("Online error: {error}"));
                            }
                        }
                    } else {
                        ui.colored_label(
                            egui::Color32::YELLOW,
                            "Read a lobby first to play online.",
                        );
                    }
                } else {
                    ui.colored_label(
                        egui::Color32::YELLOW,
                        "Load a keypair and connect to a network first.",
                    );
                }
                if let Some(error) = &session.error {
                    ui.colored_label(egui::Color32::LIGHT_RED, error);
                }
            });
    });
    Ok(())
}
