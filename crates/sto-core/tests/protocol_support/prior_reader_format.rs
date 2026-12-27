//! Independent pre-connection-exclusion durable format. Keep this fixture and its
//! copied participant codec unchanged when extending production encodings.
use serde::{Deserialize, Serialize};
use sto_core::protocol::{
    journal::{Outcome, Transaction},
    redo::Row,
    wire::GatewayReceipt,
    write_reservations::Claim,
};

#[path = "prior_reader_participant_codec.rs"]
mod participant_codec;

#[derive(Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Participant {
    pub rows: Option<Vec<Row>>,
    pub outcome: Option<Outcome>,
    pub receipt: Option<GatewayReceipt>,
    pub writer: Option<Claim>,
    #[serde(default)]
    pub reader_exclusion: bool,
}
#[derive(Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub transaction: Transaction,
    pub begun: bool,
    pub decision: Option<Outcome>,
    #[serde(with = "participant_codec")]
    pub participant: Option<Participant>,
}
#[derive(Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Record {
    Begin(Transaction),
    Prepare {
        transaction: Transaction,
        rows: Vec<Row>,
        receipt: Option<GatewayReceipt>,
    },
    Decide {
        transaction: Transaction,
        outcome: Outcome,
    },
    Complete {
        transaction: Transaction,
        outcome: Outcome,
    },
    PrepareWriter {
        transaction: Transaction,
        rows: Vec<Row>,
        writer: Claim,
    },
    PrepareExclusive {
        transaction: Transaction,
        rows: Vec<Row>,
        writer: Claim,
    },
}
