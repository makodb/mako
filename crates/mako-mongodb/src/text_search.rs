//! Native MongoDB text indexes and language processing.
pub(crate) mod catalog;
pub(crate) mod index;
mod language;
mod scan;
mod search;
mod unicode8;

pub(crate) use scan::{planning, Alternative, Options, Scan};
pub(crate) use search::Request;
