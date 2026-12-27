//! Composition target for the SQL model and production protocol decisions.
#![allow(dead_code)]
pub mod storage;
pub mod refinement;
pub mod transaction;
#[path = "../../crates/sto-core/src/protocol/verified/two_phase.rs"]
pub mod two_phase;
#[path = "../../crates/sto-core/src/protocol/verified/occ.rs"]
pub mod occ;
pub mod protocol;
pub mod staging;
pub mod statements;
pub mod connection;
pub mod utilities;
pub mod transfer;
pub mod api;
pub mod rowid;
#[path = "../../sql/mako-sql/src/verified.rs"]
pub mod sql_verified;
#[path = "../../crates/mako-sql-storage/src/verified.rs"]
pub mod tree_verified;
#[path = "../../crates/mako-kv/src/staged/verified.rs"]
pub mod kv_verified;
#[path = "../../sql/mako-sql-capi/src/verified.rs"]
pub mod capi_verified;
pub mod mako;
pub mod tree_bridge;
pub mod session_bridge;
pub mod journal_bridge;
// Verus compiles all leaf modules in this crate. Resolve the two adapters'
// mako_kv::ErrorKind imports to the same type that Cargo exports.
extern crate self as mako_kv;
#[path = "../../crates/mako-kv/src/error_kind.rs"]
pub mod error_kind;
pub use error_kind::ErrorKind;
