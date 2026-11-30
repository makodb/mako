//! Native byte-row contracts shared by storage adapters and the protocol.
//! Limits describe payloads, not a new encoding of user keys or values.
/// Direct RocksDB rows. Optional native Masstree still has its own 1 KiB limit.
pub const MAX_KEY: usize = 1024 * 1024;
pub const MAX_VALUE: usize = 16 * 1024 * 1024;
/// Includes the complete encoded prepare record, keys and transaction metadata.
pub const MAX_TRANSACTION_BYTES: usize = 32 * 1024 * 1024;
/// Journal identity and RPC envelopes are outside the prepare-record budget.
pub const MAX_MESSAGE_BYTES: usize = MAX_TRANSACTION_BYTES + 64 * 1024;
