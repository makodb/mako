//! Production protocol decisions verified without a storage or transport backend.
#![forbid(unsafe_code)]
pub mod admission;
pub mod two_phase;
pub mod recovery;
pub mod read_view;
pub mod read_lease;
pub mod write_reservation;
pub mod reader_exclusion;
