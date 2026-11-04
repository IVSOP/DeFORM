//! Requires the kart-selected program and standard kart server on the localhost stack.
#![cfg(feature = "server")]

use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use deform_core::{
    Pubkey,
    accounts::{
        DeformAccount,
        lobby::{Lobby, LobbyState, Network},
    },
    game_program_client::{GameProgramClient, ReadyArgs},
};
use kart::{
    logic::*,
    network::{KartQuic, NoAuth},
    solana::anchor_client::{GAME_PROGRAM, KartAnchorClient},
};
use solana_rpc_client::rpc_client::RpcClient;
use solana_sdk::{message::Message, signature::Keypair, signer::Signer, transaction::Transaction};
use tokio_util::sync::CancellationToken;

fn send(rpc: &RpcClient, signer: &Keypair, instruction: solana_instruction::Instruction) {
    let message = Message::new(&[instruction], Some(&signer.pubkey()));
    let transaction = Transaction::new(&[signer], message, rpc.get_latest_blockhash().unwrap());
    rpc.send_and_confirm_transaction(&transaction).unwrap();
}

#[test]
#[ignore = "requires the kart localhost Docker stack; runs a complete two-client race and on-chain settlement"]
fn create_join_ready_race_and_settle() {
    // Deliberately fixed to localhost: this test funds disposable wallets only on
    // the test validator and never submits transactions to a public cluster.
    let rpc = RpcClient::new_with_timeout_and_commitment(
        "http://127.0.0.1:8899",
        Duration::from_secs(10),
        "processed".parse().unwrap(),
    );
    rpc.get_health().unwrap();
    let wallets = [Arc::new(Keypair::new()), Arc::new(Keypair::new())];
    for wallet in &wallets {
        let signature = rpc
            .request_airdrop(&wallet.pubkey(), 2_000_000_000)
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while !rpc.confirm_transaction(&signature).unwrap() {
            assert!(Instant::now() < deadline, "airdrop timed out");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let (pda, _) = Lobby::<KartGame>::find_program_address(id, &GAME_PROGRAM);
    let keys = wallets
        .each_ref()
        .map(|wallet| Pubkey::new_from_array(wallet.pubkey().to_bytes()));
    let program = KartAnchorClient;
    send(
        &rpc,
        &wallets[0],
        program
            .create_lobby_ix(keys[0], pda, id, Network::default())
            .unwrap(),
    );
    send(
        &rpc,
        &wallets[1],
        program.join_lobby_ix(keys[1], pda, id).unwrap(),
    );
    for (wallet, user) in wallets.iter().zip(keys) {
        send(
            &rpc,
            wallet,
            program
                .ready_ix(ReadyArgs::Web2 {
                    user,
                    lobby: pda,
                    id,
                })
                .unwrap(),
        );
    }
    let DeformAccount::Lobby(initial) =
        DeformAccount::<KartGame>::from_bytes(&rpc.get_account_data(&pda).unwrap()).unwrap()
    else {
        panic!("not a lobby")
    };
    let clients = keys.map(|player| {
        deform_quic::new_quic_client::<KartQuic>(
            "127.0.0.1:4433".into(),
            "localhost".into(),
            initial.clone(),
            player,
            true,
            8_333,
            NoAuth,
            CancellationToken::new(),
            None,
        )
        .unwrap()
    });
    let deadline = Instant::now() + Duration::from_secs(200);
    let mut settled = [false; 2];
    let mut saw_missile_fired = false;
    let mut last_report = Instant::now();
    loop {
        for (index, client) in clients.iter().enumerate() {
            let (input, finished) = {
                let shared = client.read_state().unwrap();
                assert!(shared.internal_error.is_ok(), "{:?}", shared.internal_error);
                match &shared.lobby.state {
                    LobbyState::Ongoing(ongoing) => {
                        let state = &ongoing.tick_info.game_state;
                        // A close-range missile can hit in its launch tick, so
                        // its longer spin-out also proves a shot reached authority.
                        saw_missile_fired |= !state.missiles.is_empty()
                            || state.karts.values().any(|kart| kart.stun_ticks > 65);
                        (kart_bot(state, &keys[index], &KartInputs::default()), false)
                    }
                    LobbyState::Finished(result) => {
                        assert!(
                            result
                                .0
                                .tick_info
                                .game_state
                                .karts
                                .values()
                                .all(|kart| kart.finish_tick.is_some())
                        );
                        (KartInputs::default(), true)
                    }
                    _ => (KartInputs::default(), false),
                }
            };
            settled[index] |= finished;
            if !settled[index] {
                if let Err(error) = client.set_inputs(input) {
                    let shared = client.read_state().unwrap();
                    assert!(
                        matches!(shared.lobby.state, LobbyState::Finished(_)),
                        "input channel closed before Finish: {error}"
                    );
                    settled[index] = true;
                }
            }
        }
        if settled.iter().all(|done| *done) {
            break;
        }
        assert!(Instant::now() < deadline, "race/settlement timed out");
        if last_report.elapsed() > Duration::from_secs(10) {
            eprintln!(
                "race tick {}, awaiting complete race and settlement",
                read_tick(&clients[0])
            );
            last_report = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    for client in clients {
        client.shutdown();
    }
    assert!(
        saw_missile_fired,
        "race must exercise the new missile over QUIC"
    );
    assert_eq!(
        rpc.get_balance(&pda).unwrap(),
        0,
        "settlement must close the lobby and refund rent"
    );
}

fn read_tick(client: &deform_core::DeformClient<KartGame>) -> u64 {
    match &client.read_state().unwrap().lobby.state {
        LobbyState::Ongoing(ongoing) => ongoing.tick_info.game_state.tick as u64,
        LobbyState::Finished(finished) => finished.0.tick_info.game_state.tick as u64,
        _ => 0,
    }
}
