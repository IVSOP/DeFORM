//! Standard QUIC binding: on-chain lobby discovery and default on-chain settlement.
use deform_quic::{DeformQuicLogic, UserIdentification};
use wincode::{SchemaRead, SchemaWrite};

use crate::{
    logic::{KartError, KartGame},
    solana::anchor_client::KartAnchorClient,
};

#[derive(Clone, Debug, SchemaRead, SchemaWrite)]
pub struct NoAuth;

#[derive(Clone, Debug)]
pub struct KartQuic;

impl DeformQuicLogic for KartQuic {
    type CustomReliableMessage = NoAuth;
    type Auth = NoAuth;
    type UserLogic = KartGame;
    type ProgramClient = KartAnchorClient;
    const COMPRESSION: i32 = 1;

    fn authorize_connection(_: &UserIdentification<Self>) -> Result<(), KartError> {
        // Same development policy as Pong. The standard server checks membership
        // against the lobby fetched from the deployed program.
        Ok(())
    }
    // Keep the default on_match_end: submit write_and_close and settle scores.
}
