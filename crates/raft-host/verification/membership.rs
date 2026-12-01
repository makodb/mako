//! Separate Raft component proof; the pinned specification is verified first.
pub use glr::protocol;
#[path = "../src/membership_core.rs"]
pub mod membership_core;
pub mod membership_model;
pub mod host_membership;
