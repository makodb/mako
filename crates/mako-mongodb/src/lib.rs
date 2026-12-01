//! MongoDB client compatibility over Mako. See the compatibility inventory for
//! implemented behavior; this crate does not yet implement the complete API.
#![forbid(unsafe_code)]

mod aggregate;
mod aggregation_names;
mod arithmetic;
mod branch_rows;
mod catalog;
mod codec;
mod collation;
pub mod command;
mod compare;
mod cursor_batch;
pub mod document;
pub mod error;
mod expression;
mod expression_value;
mod hint;
mod identifier_index;
mod index_bounds;
mod index_branches;
mod index_catalog;
mod index_command;
mod index_key;
mod index_scan;
mod index_spec;
mod insert;
mod key;
mod merge_slots;
mod ordered_key;
mod pipeline_stage;
mod plan_cache;
mod plan_cache_clear;
mod plan_trial;
mod predicate;
mod projection;
mod query;
mod record_set;
mod regex;
mod secondary_bounds;
mod secondary_merge;
mod secondary_scan;
mod secondary_step;
mod secondary_trial;
mod secondary_type_bounds;
pub mod server;
mod sort;
pub mod storage;
mod update;
mod update_array;
mod update_pipeline;
mod update_value;
mod value_view;
pub mod wire;

pub const MAX_BSON_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_MESSAGE_BYTES: usize = 48_000_000;
pub const MAX_WRITE_BATCH_SIZE: usize = 100_000;
