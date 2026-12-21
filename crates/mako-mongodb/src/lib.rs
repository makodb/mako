//! MongoDB client compatibility over Mako. See the compatibility inventory for
//! implemented behavior; this crate does not yet implement the complete API.
#![forbid(unsafe_code)]

// Load large traces only in the tests that use them. Embedding the corpus
// forced even a single filtered test to link every reference response.
#[cfg(test)]
fn test_fixture(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

mod administrative;
mod aggregate;
mod aggregation_names;
mod arithmetic;
mod authorization;
mod branch_rows;
mod bson_diagnostic;
mod capped;
mod catalog;
mod change_stream;
#[cfg(test)]
mod checksum_tests;
mod cluster_parameters;
mod clustered;
mod codec;
mod collation;
mod collection_source;
mod collection_stats;
mod collection_validation_options;
mod collection_validator;
pub mod command;
mod command_catalog;
mod command_listing;
mod commit_quorum;
mod compare;
mod compression;
mod connection_diagnostic;
mod count;
mod cursor_batch;
mod cursor_diagnostic;
mod data_size;
mod database_listing;
mod database_stats;
mod ddl_request;
mod deployment_command;
mod deployment_stage;
mod distinct;
pub mod document;
pub mod error;
mod explain;
mod explain_work;
mod expression;
mod expression_value;
mod feature_commands;
mod filemd5;
mod find_modify;
mod geo;
mod hint;
mod identifier_index;
mod index_bounds;
mod index_branches;
mod index_catalog;
mod index_command;
mod index_key;
mod index_modify;
mod index_scan;
mod index_spec;
mod insert;
mod javascript;
mod key;
mod key_string;
mod legacy_value;
#[path = "expression_hash_md5.rs"]
mod md5;
mod merge_slots;
mod n_accumulator;
mod n_selection;
mod object_id;
mod object_merge;
mod operation;
mod operation_command;
mod operation_source;
mod operation_statement;
mod ordered_key;
mod parameters;
mod pipeline_stage;
mod plan_cache;
mod plan_cache_clear;
mod plan_trial;
mod predicate;
mod profiler;
mod projection;
mod quantile;
mod query;
mod query_controls;
mod query_sampling;
mod query_settings;
mod query_source;
mod read_deadline;
mod read_metadata;
mod record_set;
mod regex;
mod replica;
mod request_fields;
mod request_metadata;
mod router;
mod search_index;
mod secondary_bounds;
mod secondary_merge;
mod secondary_scan;
mod secondary_sort_trial;
mod secondary_step;
mod secondary_trial;
mod secondary_type_bounds;
mod selection_order;
pub mod server;
mod server_admin;
mod session;
mod session_cache;
mod session_command;
mod session_listing;
pub mod session_options;
mod session_targets;
mod sort;
mod split_vector;
pub mod startup;
pub mod storage;
mod storage_options;
mod text_search;
mod timeseries;
mod tls;
mod transaction_command;
mod update;
mod update_array;
mod update_pipeline;
mod update_value;
mod validate;
mod value_view;
mod view;
mod wildcard;
pub mod wire;
mod wire_bson;
mod write_concern;
mod write_scan;

pub const MAX_BSON_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_MESSAGE_BYTES: usize = 48_000_000;
pub const MAX_WRITE_BATCH_SIZE: usize = 100_000;
