//! Outcome classification shared by the retained KV reader and SQL proofs.
use vstd::prelude::*;

verus! {

/// Client error categories, including an explicitly uncertain distributed outcome.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorKind {
    Busy,
    TryAgain,
    InvalidArgument,
    NotSupported,
    IOError,
    Corruption,
    Aborted,
    Incomplete,
    UnknownCommit,
    /// Every participant confirmed Commit, but the retained reader was lost.
    /// Never retry the write or resolve this as an uncertain transaction.
    CommittedFailure,
}

// None is unresolved. A known commit can still return an error when a
// requested reader was lost. Never advertise it as an abort.
pub fn terminal(commit: bool, failure: Option<ErrorKind>) -> (out: Option<bool>)
    ensures
        out.is_none() <==> failure == Some(ErrorKind::UnknownCommit),
        out == Some(true) <==> (failure.is_none() && commit)
            || failure == Some(ErrorKind::CommittedFailure),
        out == Some(false) <==> (failure.is_none() && !commit)
            || (failure.is_some() && failure != Some(ErrorKind::UnknownCommit)
                && failure != Some(ErrorKind::CommittedFailure)),
{
    match failure {
        None => Some(commit),
        Some(ErrorKind::UnknownCommit) => None,
        Some(ErrorKind::CommittedFailure) => Some(true),
        _ => Some(false),
    }
}

} // verus!
