#[cfg(feature = "client")]
use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[cfg(feature = "client")]
mod client;
#[cfg(feature = "client")]
mod menu;
#[cfg(feature = "server")]
mod server;

#[derive(Parser)]
#[command(about = "DEFORM Kart — offline and QUIC racing with on-chain lobbies and settlement")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Open the lobby menu, or jump into a local bot race with --offline.
    #[cfg(feature = "client")]
    Run {
        #[arg(long, env = "WALLET")]
        wallet: Option<PathBuf>,
        #[arg(long)]
        offline: bool,
        #[arg(long, default_value = "6", value_parser = clap::value_parser!(u8).range(1..=8))]
        racers: u8,
        #[arg(long)]
        autopilot: bool,
    },
    /// Run the standard QUIC authority with on-chain lobby discovery and settlement.
    #[cfg(feature = "server")]
    Serve {
        #[arg(long, default_value = "4433", env = "PORT")]
        port: u16,
        #[arg(long, default_value = "https://api.devnet.solana.com", env = "RPC_URL")]
        rpc_url: String,
        #[arg(
            long,
            default_value = "../anchor_program/PRIVATE_DO_NOT_PUBLISH_THIS/admin.json",
            env = "KEYPAIR_PATH"
        )]
        keypair: String,
    },
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        #[cfg(feature = "client")]
        Command::Run {
            wallet,
            offline,
            racers,
            autopilot,
        } => client::run_game(wallet, offline, racers as usize, autopilot),
        #[cfg(feature = "server")]
        Command::Serve {
            port,
            rpc_url,
            keypair,
        } => {
            tracing_subscriber::fmt()
                .with_env_filter(
                    tracing_subscriber::EnvFilter::try_from_default_env()
                        .unwrap_or_else(|_| "info".into()),
                )
                .init();
            server::serve(port, &rpc_url, &keypair)
        }
    }
}
