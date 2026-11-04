//! A rollback-friendly kart racer shared by the renderer, offline bots and QUIC server.
pub mod logic;
#[cfg(feature = "bin")]
pub mod network;
pub mod solana;

#[cfg(feature = "bin")]
#[rustfmt::skip]
pub mod generated;
#[cfg(feature = "bin")]
pub const ANCHOR_PROGRAM_ID: deform_core::Pubkey = generated::ANCHOR_PROGRAM_ID;
