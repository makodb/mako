// raft-core: the Raft core that Verus checks. Plain Rust in
// the Verus subset -- no unsafe, FFI, locks, atomics, hashing, logging or
// clock reads. The shell (src/deptran/raft/shell, rt/) holds the
// rest and calls in.
#![forbid(unsafe_code)]

// The platform: x86-64, where usize is 64 bits. In a module of its own so
// the allow covers only what the erased declaration expands to.
#[allow(unused_braces)]
mod platform {
    vstd::prelude::verus! {
        global size_of usize == 8;
    }
}

pub mod helpers;
pub mod logging;
pub mod log;
pub mod node;
pub mod heartbeat;
pub mod progress;
pub mod pending;
pub mod authority;
pub mod output;
pub mod election;
pub mod event;
// [M12] the proof side: Verus only (scripts/verus/verify_core.sh)
#[cfg(verus_keep_ghost)]
pub mod coupling;

pub use helpers::*;
pub use logging::*;
pub use log::*;
pub use node::*;
pub use heartbeat::*;
pub use progress::*;
pub use pending::*;
pub use authority::*;
pub use output::*;
pub use election::*;
pub use event::*;

pub mod retention;

pub mod membership;

#[cfg(verus_keep_ghost)]
pub mod membership_coupling;

#[cfg(verus_keep_ghost)]
pub mod append_refinement;

#[cfg(verus_keep_ghost)]
pub mod batch_refinement;

#[cfg(verus_keep_ghost)]
pub mod election_refinement;

pub mod append_scan;

#[cfg(verus_keep_ghost)]
pub mod response_refinement;

#[cfg(verus_keep_ghost)]
pub mod snapshot_refinement;

#[cfg(verus_keep_ghost)]
pub mod configuration_replay;

pub mod send_refinement;

#[cfg(verus_keep_ghost)]
pub mod voter_batch_refinement;

#[cfg(verus_keep_ghost)]
pub mod history_composition;

pub mod send_capture;

#[cfg(verus_keep_ghost)]
pub mod term_refinement;
