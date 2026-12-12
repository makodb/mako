#!/usr/bin/env python3
"""Run real drivers and compare supported behavior with pinned MongoDB 8.0."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import selectors
import shutil
import socket
import subprocess
import tempfile
import time

import pymongo
from bson import BSON, Binary, Code, DBRef, Decimal128, Int64, ObjectId, Regex, Timestamp
from datetime import datetime
from pymongo.errors import BulkWriteError, DuplicateKeyError, OperationFailure, PyMongoError
from pymongo.server_api import ServerApi
from catalog_cases import catalog_cases, database_drop_cases
from query_cases import query_cases
from explain_cases import explain_envelopes, explain_find, explain_wire
from explain_nested_cases import explain_nested_find
from explain_sort_cases import explain_sort
from explain_sort_options_cases import explain_sort_options
from explain_sort_paths_cases import explain_sort_paths
from explain_sort_bounds_cases import explain_sort_bounds
from explain_point_cases import explain_point_forms
from explain_point_values_cases import explain_point_values
from explain_identifier_cases import explain_index_points, explain_identifier_ranges, explain_identifier_values
from expression_set_write_cases import expression_set_write_plans
from aggregate_point_cases import aggregate_point_rewrites, aggregate_point_values
from list_commands_cases import list_commands_envelopes, list_commands_wire
from lookup_cases import lookup_envelopes, lookup_equality, lookup_pipelines, lookup_intermediates
from lookup_cache_cases import lookup_uncorrelated_cache
from lookup_cache_scope_cases import lookup_cache_scope
from lookup_cache_prefix_cases import lookup_cache_prefix
from lookup_cache_dependencies_cases import lookup_cache_dependencies
from lookup_local_key_cases import lookup_local_keys
from lookup_local_key_plan_cases import lookup_local_key_plans
from lookup_missing_foreign_cases import lookup_missing_foreign
from lookup_outer_cases import lookup_outer_changes
from lookup_foreign_pin_cases import lookup_foreign_pins
from lookup_foreign_strategy_cases import lookup_foreign_strategies
from lookup_index_pin_cases import lookup_index_pins
from lookup_limit_cases import lookup_limits
from lookup_output_boundary_cases import lookup_output_boundaries
from lookup_array_limit_cases import lookup_array_limits
from lookup_unwind_stream_cases import lookup_unwind_stream
from lookup_unwind_shape_cases import lookup_unwind_shapes
from lookup_unwind_resource_cases import lookup_unwind_resources
from lookup_unwind_pin_cases import lookup_unwind_pins
from lookup_unwind_visibility_cases import lookup_unwind_visibility
from lookup_unwind_match_cases import lookup_unwind_matches
from lookup_match_guard_cases import lookup_match_guards
from query_constant_cases import query_constants
from query_constant_optimizer_cases import query_constant_optimizers
from expression_object_cases import expression_object
from logarithm_value_cases import logarithm_values
from logarithm_parser_cases import logarithm_parser
from facet_logarithm_rotation_cases import facet_logarithm_rotation
from logarithm_base_cases import logarithm_bases
from logarithm_precision_cases import logarithm_precision
from logarithm_context_cases import logarithm_contexts
from logarithm_signal_cases import logarithm_signaling
from logarithm_update_cases import logarithm_updates
from exponential_value_cases import exponential_values
from exponential_parser_cases import exponential_parser
from power_base_cases import power_bases
from exponential_precision_cases import exponential_precision
from exponential_context_cases import exponential_contexts
from power_integer_cases import power_integers
from power_signal_cases import power_signals
from power_order_cases import power_orders
from exponential_update_cases import exponential_updates
from trigonometric_value_cases import trigonometric_values
from trigonometric_parser_cases import trigonometric_parser
from atan2_base_cases import atan2_bases
from trigonometric_precision_cases import trigonometric_precision
from trigonometric_context_cases import trigonometric_contexts
from atan2_signal_cases import atan2_signals
from atan2_order_cases import atan2_orders
from trigonometric_update_cases import trigonometric_updates
from atan2_null_context_cases import atan2_null_contexts
from date_part_value_cases import date_part_values
from date_part_timezone_cases import date_part_timezones
from date_part_parser_cases import date_part_parser
from date_part_context_cases import date_part_contexts
from date_part_update_cases import date_part_updates
from date_part_option_cases import date_part_options
from date_part_null_context_cases import date_part_null_contexts
from array_arity_cases import array_arities
from date_part_parse_order_cases import date_part_parse_orders
from date_from_parts_value_cases import date_from_parts_values
from date_from_parts_parser_cases import date_from_parts_parser
from date_from_parts_timezone_cases import date_from_parts_timezones
from date_from_parts_precision_cases import date_from_parts_precision
from date_from_parts_context_cases import date_from_parts_contexts
from date_from_parts_update_cases import date_from_parts_updates
from date_from_parts_boundary_cases import date_from_parts_boundaries
from date_from_parts_parse_order_cases import date_from_parts_parse_orders
from date_from_parts_option_cases import date_from_parts_options
from date_from_string_value_cases import date_from_string_values
from date_from_string_parser_cases import date_from_string_parser
from date_from_string_format_cases import date_from_string_formats
from date_from_string_timezone_cases import date_from_string_timezones
from date_from_string_option_cases import date_from_string_options
from date_from_string_boundary_cases import date_from_string_boundaries
from date_from_string_context_cases import date_from_string_contexts
from date_from_string_update_cases import date_from_string_updates
from date_from_string_raw_cases import date_from_string_raw
from date_from_string_symbol_cases import date_from_string_symbols
from date_to_string_value_cases import date_to_string_values
from date_to_string_parser_cases import date_to_string_parser
from date_to_string_format_cases import date_to_string_formats
from date_to_string_timezone_cases import date_to_string_timezones
from date_to_string_option_cases import date_to_string_options
from date_to_string_context_cases import date_to_string_contexts
from date_to_string_raw_cases import date_to_string_raw
from date_to_string_update_cases import date_to_string_updates
from date_to_string_boundary_cases import date_to_string_boundaries
from date_to_string_precision_cases import date_to_string_precision
from date_arithmetic_value_cases import date_arithmetic_values
from date_arithmetic_parser_cases import date_arithmetic_parser
from date_arithmetic_amount_cases import date_arithmetic_amounts
from date_arithmetic_boundary_cases import date_arithmetic_boundaries
from date_arithmetic_calendar_cases import date_arithmetic_calendars
from date_arithmetic_timezone_cases import date_arithmetic_timezones
from date_arithmetic_context_cases import date_arithmetic_contexts
from date_arithmetic_option_cases import date_arithmetic_options
from date_arithmetic_raw_cases import date_arithmetic_raw
from date_arithmetic_update_cases import date_arithmetic_updates
from date_diff_value_cases import date_diff_values
from date_diff_parser_cases import date_diff_parser
from date_diff_option_cases import date_diff_options
from date_diff_calendar_cases import date_diff_calendars
from date_diff_timezone_cases import date_diff_timezones
from date_diff_week_cases import date_diff_weeks
from date_diff_context_cases import date_diff_contexts
from date_diff_raw_cases import date_diff_raw
from date_diff_update_cases import date_diff_updates
from date_trunc_value_cases import date_trunc_values
from date_trunc_bin_cases import date_trunc_bins
from date_trunc_boundary_cases import date_trunc_boundaries
from date_trunc_timezone_cases import date_trunc_timezones
from date_trunc_week_cases import date_trunc_weeks
from date_trunc_parser_cases import date_trunc_parser
from date_trunc_option_cases import date_trunc_options
from date_trunc_context_cases import date_trunc_contexts
from date_trunc_raw_cases import date_trunc_raw
from date_trunc_update_cases import date_trunc_updates
from hashed_index_value_cases import hashed_index_values
from hashed_index_numeric_cases import hashed_index_numeric
from hashed_index_parser_cases import hashed_index_parser
from hashed_index_context_cases import hashed_index_contexts
from hashed_index_raw_cases import hashed_index_raw
from hashed_index_boundary_cases import hashed_index_boundaries
from hashed_index_update_cases import hashed_index_updates
from view_creation_cases import view_creations
from view_cursor_cases import view_cursors
from view_catalog_cases import view_catalog
from view_read_cases import view_reads
from view_phase_cases import view_phases
from random_parser_cases import random_parser
from random_value_cases import random_values
from random_lookup_cases import random_lookups
from random_context_cases import random_contexts
from random_update_cases import random_updates
from view_query_cases import view_queries
from view_find_options_cases import view_find_options
from view_scope_cases import view_scopes
from view_builtin_plan_cases import view_builtin_plans
from index_modify_visibility_cases import index_modify_visibility
from index_modify_phase_cases import index_modify_phases
from index_modify_selection_cases import index_modify_selections
from index_modify_ttl_cases import index_modify_ttl
from index_modify_cursor_cases import index_modify_cursors
from index_modify_mixed_cases import index_modify_mixed
from index_sort_trial_cases import index_sort_trials
from index_unique_option_cases import index_unique_options
from index_unique_write_cases import index_unique_writes
from index_unique_phase_cases import index_unique_phases
from index_unique_delta_cases import index_unique_deltas
from index_unique_create_cases import index_unique_creations
from index_unique_cursor_cases import index_unique_cursors
from index_unique_violations_cases import index_unique_violations
from index_unique_conflict_cases import index_unique_conflicts
from index_unique_numeric_cases import index_unique_numerics
from index_unique_resource_cases import index_unique_resources
from collection_validator_option_cases import collection_validator_options
from collection_validator_phase_cases import collection_validator_phases
from collection_validator_write_cases import collection_validator_writes
from collection_validator_error_cases import collection_validator_errors
from schema_keyword_parser_cases import schema_keyword_parsers
from schema_keyword_value_cases import schema_keyword_values
from schema_keyword_context_cases import schema_keyword_contexts
from schema_keyword_edge_cases import schema_keyword_edges
from schema_precedence_cases import schema_precedence
from schema_semantic_precedence_cases import schema_semantic_precedence
from schema_duplicate_cases import schema_duplicates
from schema_duplicate_context_cases import schema_duplicate_contexts
from index_partial_option_cases import index_partial_options
from index_partial_write_cases import index_partial_writes
from index_partial_conflict_cases import index_partial_conflicts
from index_partial_edge_cases import index_partial_edges
from index_partial_phase_cases import index_partial_phases
from index_parallel_array_cases import index_parallel_arrays
from index_partial_plan_cases import index_partial_plans
from index_partial_plan_paths_cases import index_partial_plan_paths
from index_partial_plan_trials_cases import index_partial_plan_trials
from index_partial_plan_lifetime_cases import index_partial_plan_lifetimes
from index_partial_plan_error_cases import index_partial_plan_errors
from index_partial_plan_cache_cases import index_partial_plan_cache
from index_partial_plan_replan_cases import index_partial_plan_replans
from index_partial_plan_compound_cases import index_partial_plan_compound
from index_partial_plan_cardinality_cases import index_partial_plan_cardinality
from index_partial_plan_resource_cases import index_partial_plan_resources
from automatic_sort_cases import automatic_sort_hide_pending
from facet_memory_cases import facet_memory
from replace_diagnostic_cases import replace_diagnostics
from facet_rotation_cases import facet_rotation
from facet_pause_cases import facet_pause
from facet_stage_cases import facet_stage_cases
from facet_context_cases import facet_contexts
from facet_length_cases import facet_length
from facet_validation_cases import facet_validation_cases
from cardinality_validation_cases import cardinality_validation
from bucket_value_cases import bucket_values
from lookup_trial_cases import lookup_trial
from lookup_trial_cursor_cases import lookup_trial_cursor_pins
from lookup_trial_stream_cases import lookup_trial_stream
from bucket_stage_cases import bucket_stage_cases
from bucket_shape_cases import bucket_shapes
from bucket_context_cases import bucket_contexts
from switch_context_cases import switch_context
from bucket_validation_cases import bucket_validation
from bucket_length_cases import bucket_length
from documents_lifetime_cases import documents_lifetimes
from sort_by_count_cases import sort_by_count_cases
from sort_by_count_context_cases import sort_by_count_contexts
from documents_source_cases import documents_source_cases
from group_context_execution_cases import group_context_execution
from field_path_hint_cases import field_path_hints
from projection_cases import projection_cases
from positional_cases import positional_cases
from update_cases import update_cases
from write_reply_cases import (write_reply_limits, write_reply_truncation,
    write_reply_query_context, write_reply_query_truncation)
from find_error_cases import (find_error_auto_sort, find_error_context, find_error_bounds, find_error_plans,
    find_error_cache, aggregate_error_plans, aggregate_error_cache)
from find_error_plan_bounds_cases import find_error_plan_bounds
from secondary_expression_trial_cases import secondary_expression_trials
from automatic_sort_cases import (automatic_sort_single, automatic_sort_errors,
    automatic_sort_lifetimes, automatic_sort_catalog, automatic_sort_bounds, automatic_sort_hint_errors)
from automatic_sparse_cases import (automatic_sparse_selection, automatic_sparse_predicates,
    automatic_sparse_duplicates)
from automatic_sparse_api_cases import (automatic_sparse_api_reads, automatic_sparse_api_counts,
    automatic_sparse_api_create)
from hint_diagnostic_cases import hint_diagnostics
from distinct_cases import distinct_commands, distinct_indexes, distinct_numeric_updates
from find_modify_cases import find_modify_commands, find_modify_phases
from find_modify_selection_cases import find_modify_selection
from find_modify_diagnostic_cases import find_modify_diagnostics, find_modify_field_order
from update_let_cases import update_command_let, binding_error_contexts
from bulk_write_cases import bulk_write_commands
from bulk_write_phase_cases import bulk_write_phases
from statement_hint_cases import statement_hints
from upsert_progress_cases import upsert_unrelated_write_progress
from statement_option_cases import statement_options
from statement_scan_cases import statement_scans
from write_envelope_cases import write_envelopes
from write_envelope_phase_cases import write_envelope_phases
from write_acknowledgment_cases import write_acknowledgment
from insert_envelope_cases import insert_envelopes
from write_control_cases import write_controls
from write_ack_resource_cases import write_ack_resources
from write_duplicate_resource_cases import write_duplicate_resources
from shared_write_concern_cases import shared_write_concerns
from shared_write_concern_phase_cases import shared_write_concern_phases
from concern_provenance_cases import concern_provenance
from shared_concern_order_cases import shared_concern_order
from ddl_write_concern_cases import ddl_write_concerns
from ddl_concern_phase_cases import ddl_concern_phases
from ddl_envelope_order_cases import ddl_envelope_order
from ddl_rename_catalog_cases import ddl_rename_catalog
from database_listing_cases import database_listing
from database_listing_phase_cases import database_listing_phases
from database_listing_lifecycle_cases import database_listing_lifecycle
from database_listing_envelope_cases import database_listing_envelope
from database_stats_cases import database_stats
from database_stats_phase_cases import database_stats_phases
from database_stats_lifecycle_cases import database_stats_lifecycle
from collection_stats_cases import collection_stats
from collection_stats_phase_cases import collection_stats_phases
from collection_stats_lifecycle_cases import collection_stats_lifecycle
from data_size_cases import data_size
from data_size_phase_cases import data_size_phases
from data_size_range_cases import data_size_ranges
from data_size_lifecycle_cases import data_size_lifecycle
from data_size_record_cases import data_size_records
from session_metadata_cases import session_metadata
from session_phase_cases import session_phases
from session_cursor_cases import session_cursors
from session_option_cases import session_options
from session_cache_suite import session_cache_suite
from record_order_cases import record_order_suite
from read_concern_cases import read_concern_validation, read_concern_phases
from read_concern_raw_cases import read_concern_raw, read_concern_wire, read_concern_operations
from read_concern_cursor_cases import read_concern_cursors
from read_preference_cases import read_preference_validation, read_preference_phases
from read_preference_raw_cases import read_preference_raw, read_preference_wire
from read_preference_cursor_cases import read_preference_cursors
from compression_cases import compression_captured_frames, compression_negotiation
from compression_driver_cases import compression_pymongo
from compression_runtime_cases import compression_limits, compression_operations, compression_malformed_transport, compression_large_batches
from wire_bson_cases import wire_bson_structure, wire_bson_envelopes, wire_bson_limits, wire_bson_comments
from legacy_bson_cases import (legacy_bson_storage, legacy_bson_queries, legacy_bson_expressions,
                               legacy_bson_regexes, legacy_bson_indexes, legacy_bson_regex_expressions)
from raw_field_name_cases import raw_field_names, raw_field_name_identity, raw_field_name_paths
from read_deadline_cases import read_deadline_validation
from read_deadline_runtime_cases import read_deadline_execution, read_deadline_batches, read_deadline_continuations, read_deadline_database_listing
from bulk_multi_hint_cases import bulk_multi_hints
from bulk_multi_scan_cases import bulk_multi_scans
from bulk_multi_arithmetic_cases import bulk_multi_arithmetic
from bulk_multi_delete_cases import (bulk_multi_delete_memory, bulk_multi_delete_byte_cap,
    bulk_multi_delete_prior_commits, bulk_multi_delete_timed_drains)
from bulk_write_edge_cases import bulk_write_edges
from bulk_write_constant_cases import bulk_write_constant_queries
from bulk_write_cursor_cases import (bulk_write_cursor_boundaries, bulk_write_result_limits,
    bulk_write_reply_sizes, bulk_write_oversized_results)
from distinct_edge_cases import distinct_paths, distinct_validation, distinct_response_limits
from distinct_query_cases import distinct_query_plans
from query_constant_false_cases import query_constant_false_diagnostics, query_constant_false_evaluation
from hint_diagnostic_edge_cases import (hint_diagnostic_normalization, hint_diagnostic_values,
    hint_diagnostic_options, hint_diagnostic_catalog)
from read_collation_cases import (read_collation_parser, read_collation_phases, read_collation_binary)
from arithmetic_cases import arithmetic_cases
from field_update_cases import field_update_cases
from array_update_cases import array_update_cases
from array_filter_cases import array_filter_cases
from pipeline_update_cases import pipeline_update_cases, pipeline_cold_clock_cases
from timestamp_write_cases import timestamp_write_cases, timestamp_write_concurrency
from timestamp_context_cases import timestamp_context_cases
from insert_growth_cases import insert_growth_cases, insert_growth_updates
from insert_growth_read_cases import insert_growth_reads
from wire_depth_cases import wire_depth_cases, wire_depth_envelopes
from identifier_depth_cases import identifier_depth_cases
from secondary_depth_cases import secondary_depth_cases, secondary_depth_cursors
from group_minmax_cases import (group_minmax_ties, group_minmax_parser, group_minmax_initializers, group_minmax_roots, group_minmax_values, group_minmax_evaluation, group_minmax_bson, group_minmax_memory, group_minmax_cursors, group_minmax_dynamic, group_minmax_keys)
from group_minmax_edge_cases import group_minmax_raw_order, group_minmax_error_order
from group_quantile_cases import (group_quantile_parser, group_quantile_values, group_quantile_compression,
                                  group_quantile_evaluation, group_quantile_bson, group_quantile_cursors)
from aggregate_let_cases import (aggregate_let_parser, aggregate_let_precedence,
                                 aggregate_let_pipeline, aggregate_let_cursors)
from connection_lifetime_cases import connection_idle_cases
from expression_sort_array_cases import (expression_sort_array_parser, expression_sort_array_directions, expression_sort_array_paths_parser, expression_sort_array_order, expression_sort_array_values, expression_sort_array_ordering, expression_sort_array_ties, expression_sort_array_folding)
from expression_sort_array_raw_cases import expression_sort_array_raw
from expression_string_cases import (expression_string_parser, expression_string_values, expression_string_order,
                                     expression_string_optimization, expression_string_bindings,
                                     expression_string_pruning, expression_string_arity)
from expression_string_raw_cases import expression_string_raw
from expression_string_resource_cases import expression_string_resources
from expression_string_context_cases import (expression_string_scopes, expression_string_updates, expression_string_composition)
from expression_string_boundary_cases import expression_string_boundaries
from expression_string_position_cases import (expression_string_position_parser,
    expression_string_position_values, expression_string_position_unicode, expression_string_position_order,
    expression_string_position_optimization, expression_string_position_pruning,
    expression_string_position_initializers)
from expression_string_position_context_cases import (expression_string_position_raw,
    expression_string_position_scopes, expression_string_position_updates,
    expression_string_position_composition, expression_string_position_resources)
from expression_trim_cases import (expression_trim_parser, expression_trim_values, expression_trim_order,
    expression_trim_optimization, expression_trim_initializers, expression_trim_unicode)
from expression_trim_context_cases import (expression_trim_limits, expression_trim_raw, expression_trim_scopes,
    expression_trim_updates, expression_trim_composition, expression_trim_resources)
from expression_replace_one_cases import (expression_replace_one_parser, expression_replace_one_values,
    expression_replace_one_unicode, expression_replace_one_order, expression_replace_one_optimization,
    expression_replace_one_initializers, expression_replace_one_nested)
from expression_replace_one_context_cases import (expression_replace_one_raw, expression_replace_one_scopes,
    expression_replace_one_updates, expression_replace_one_composition, expression_replace_one_resources)
from expression_replace_all_cases import (
    expression_replace_all_parser,
    expression_replace_all_values,
    expression_replace_all_unicode,
    expression_replace_all_order,
    expression_replace_all_optimization,
    expression_replace_all_initializers,
    expression_replace_all_nested)
from expression_replace_all_context_cases import (
    expression_replace_all_raw,
    expression_replace_all_scopes,
    expression_replace_all_updates,
    expression_replace_all_composition,
    expression_replace_all_resources)
from expression_cast_cases import (expression_cast_fixtures, expression_cast_parser,
    expression_cast_optimization, expression_cast_scopes, expression_cast_updates)
from expression_cast_resource_cases import (expression_cast_resources, expression_cast_input_resources,
    expression_cast_cursor_resources)
from expression_sqrt_cases import (expression_sqrt_parser, expression_sqrt_values,
    expression_sqrt_precision, expression_sqrt_optimization, expression_sqrt_legacy,
    expression_sqrt_updates, expression_sqrt_unary_nulls, expression_sqrt_regex_bindings)
from expression_regex_cases import (expression_regex_parser, expression_regex_values,
    expression_regex_matches, expression_regex_order, expression_regex_optimization)
from expression_regex_context_cases import (expression_regex_raw, expression_regex_scopes,
    expression_regex_updates, expression_regex_resources, expression_regex_capture_limits)
from expression_regex_nested_cases import expression_regex_nested
from regex_utf8_cases import regex_utf8_inputs
from expression_replace_all_bytes_cases import (
    expression_replace_all_bytes,
    expression_replace_all_buffer_limits,
    expression_replace_all_generated_bytes)
from expression_sort_array_resource_cases import expression_sort_array_resources, expression_sort_array_exact_sizes
from expression_sort_array_context_cases import (expression_sort_array_scopes, expression_sort_array_updates, expression_sort_array_command_bindings, expression_sort_array_composition, expression_sort_array_cursors)
from expression_planner_cases import (expression_planner_depth, expression_planner_operators, expression_planner_phase, expression_planner_queries, expression_planner_precedence)
from expression_planner_bytes_cases import (expression_planner_byte_size, expression_planner_byte_order,
                                          expression_planner_byte_exact, expression_planner_byte_projection)
from expression_zip_cases import (expression_zip_parser, expression_zip_order, expression_zip_values, expression_zip_defaults, expression_zip_folding, expression_zip_missing)
from expression_zip_context_cases import (expression_zip_updates, expression_zip_command_bindings, expression_zip_composition, expression_zip_cursors)
from expression_zip_pipeline_cases import (expression_zip_pipeline)
from expression_zip_raw_cases import (expression_zip_raw, expression_zip_missing_sets, expression_zip_group_missing)
from expression_zip_resource_cases import (expression_zip_memory, expression_zip_constant_memory, expression_zip_scan_memory)
from expression_iteration_cases import (expression_iteration_parser, expression_iteration_names, expression_iteration_parse_order, expression_iteration_values, expression_iteration_scope, expression_iteration_order, expression_iteration_folding, expression_iteration_limits_argument, expression_iteration_api)
from expression_iteration_context_cases import (expression_iteration_updates, expression_iteration_command_bindings, expression_iteration_composition, expression_iteration_cursors)
from expression_iteration_api_cases import (expression_iteration_api_commands)
from expression_iteration_raw_cases import (expression_iteration_raw)
from expression_iteration_resource_cases import (expression_iteration_memory, expression_iteration_depth, expression_iteration_depth_backoff)
from expression_let_cases import (expression_let_parser, expression_let_names, expression_let_parse_order,
    expression_let_scope, expression_let_order, expression_let_folding, expression_let_variables,
    expression_let_values, expression_let_unused, expression_let_classification, expression_let_execution)
from expression_let_lowering_cases import expression_let_lowering
from expression_let_initializer_cases import expression_let_initializers, expression_let_initializer_reuse
from expression_let_context_cases import (expression_let_updates, expression_let_command_bindings,
    expression_let_composition, expression_let_cursors)
from expression_let_operator_cases import expression_let_operators
from expression_let_reachability_cases import expression_let_reachability
from expression_let_raw_cases import expression_let_raw
from expression_let_resource_cases import expression_let_limits, expression_let_shared, expression_let_depth
from expression_field_cases import (expression_field_parser, expression_field_keys,
    expression_field_unknown_children, expression_field_values, expression_field_order,
    expression_field_folding, expression_field_mutations, expression_field_raw)
from expression_field_raw_literal_cases import expression_field_raw_literals
from expression_field_context_cases import (expression_field_updates, expression_field_variables,
    expression_field_composition, expression_field_cursors)
from expression_field_resource_cases import (expression_field_shared, expression_field_depth,
    expression_field_limits)
from expression_conversion_cases import (expression_conversion_parser, expression_conversion_values,
    expression_conversion_shapes, expression_conversion_computed, expression_conversion_folding,
    expression_conversion_roundtrip, expression_conversion_raw, expression_conversion_null_composition)
from expression_conversion_context_cases import (expression_conversion_updates, expression_conversion_variables,
    expression_conversion_composition, expression_conversion_cursors)
from expression_conversion_resource_cases import (expression_conversion_shared, expression_conversion_depth,
    expression_conversion_limits)
from expression_lookup_cases import (expression_lookup_parser, expression_lookup_truth,
    expression_lookup_membership, expression_lookup_bounds, expression_lookup_spans,
    expression_lookup_order, expression_lookup_folding, expression_lookup_raw)
from expression_lookup_context_cases import (expression_lookup_updates, expression_lookup_variables,
    expression_lookup_composition, expression_lookup_cursors, expression_lookup_shared,
    expression_lookup_large_cache)
from expression_set_cases import (expression_set_parser, expression_set_values,
    expression_set_order, expression_set_folding, expression_set_execution,
    expression_set_nested, expression_set_matches)
from expression_set_context_cases import (expression_set_updates, expression_set_variables,
    expression_set_group_keys)
from expression_set_resource_cases import expression_set_limits, expression_set_shared
from find_let_cases import find_let_parser, find_let_precedence, find_let_queries, find_let_cursors
from expression_sequence_cases import (expression_sequence_parser, expression_sequence_values,
    expression_sequence_order, expression_sequence_spans, expression_sequence_optimization)
from expression_sequence_order_cases import (expression_sequence_range_order,
    expression_sequence_folding, expression_sequence_array_order)
from expression_sequence_context_cases import (expression_sequence_group_composition,
    expression_sequence_updates, expression_sequence_composition, expression_sequence_variables)
from expression_sequence_resource_cases import (expression_sequence_concat_limits,
    expression_sequence_range_limits, expression_sequence_object_limits,
    expression_sequence_shared_intermediates)
from expression_sequence_cache_cases import expression_sequence_cached_limits
from expression_measure_cases import (expression_measure_parser, expression_measure_values,
    expression_measure_groups, expression_measure_optimization, expression_measure_group_composition,
    expression_measure_updates, expression_measure_composition, expression_measure_variables,
    expression_measure_shared_intermediates)
from expression_measure_resource_cases import (expression_measure_resources, expression_measure_depth,
    expression_measure_size_boundaries, expression_measure_raw_types, expression_measure_cached_depth)
from expression_measure_document_cases import expression_measure_documents
from expression_literal_binary_cases import expression_literal_binary_cases
from expression_intermediate_cleanup_cases import expression_intermediate_cleanup_cases
from expression_bitwise_cases import (
    expression_bitwise_parser,
    expression_bitwise_values,
    expression_bitwise_groups,
    expression_bitwise_optimization,
    expression_bitwise_group_composition,
    expression_bitwise_updates,
    expression_bitwise_composition,
    expression_bitwise_variables,
    expression_bitwise_shared_intermediates,
    expression_bitwise_pairs,
    expression_bitwise_vectors,
    expression_bitwise_folding,
    expression_bitwise_group_execution)
from expression_round_cases import (expression_round_parser, expression_mod_values,
    expression_round_values, expression_mod_precision, expression_round_precision,
    expression_round_default, expression_round_order, expression_round_optimization,
    expression_round_updates, expression_round_composition, expression_round_variables)
from expression_round_context_cases import (expression_round_group_context,
    expression_round_shared_intermediates)
from expression_unary_cases import (expression_unary_parser, expression_unary_values,
    expression_unary_groups, expression_unary_precision, expression_unary_optimization,
    expression_unary_group_composition, expression_unary_updates, expression_unary_composition,
    expression_unary_variables, expression_unary_shared_intermediates)
from expression_binary_cases import (expression_binary_parser, expression_binary_values,
    expression_binary_precision, expression_binary_nan_payloads, expression_binary_order,
    expression_binary_optimization, expression_binary_updates, expression_binary_composition,
    expression_binary_variables)
from expression_math_cases import (expression_math_parser, expression_math_values,
    expression_math_groups, expression_math_group_values, expression_math_group_order,
    expression_math_optimization, expression_math_updates, expression_math_composition,
    expression_math_variables, expression_math_nan_payloads)
from expression_merge_cases import (expression_merge_parser, expression_merge_values,
    expression_merge_evaluation, expression_merge_updates, expression_merge_composition,
    expression_merge_bson, expression_merge_variables, expression_merge_memory)
from expression_n_cases import (expression_n_parser, expression_n_bounds, expression_n_values,
    expression_n_evaluation, expression_n_updates, expression_n_renames, expression_n_variables,
    expression_n_bson, expression_n_memory)
from expression_context_cases import expression_search_meta_reads, expression_search_meta_commands
from expression_accumulator_cases import (expression_accumulator_parser, expression_accumulator_values,
    expression_accumulator_optimization, expression_accumulator_evaluation, expression_accumulator_updates,
    expression_accumulator_composition, expression_accumulator_variables, group_deviation_payloads)
from expression_quantile_cases import (expression_quantile_parser, expression_quantile_values,
    expression_quantile_selection, expression_quantile_updates, expression_quantile_evaluation,
    expression_quantile_variables, expression_quantile_scalar_bson, expression_quantile_large_arrays,
    expression_quantile_composition, expression_quantile_renames)
from group_ranked_cases import (group_ranked_n_initializers, group_ranked_n_roots, group_ranked_n_values, group_ranked_n_evaluation, group_ranked_n_bson, group_ranked_n_memory, group_ranked_n_cursors, group_ranked_n_dynamic, group_ranked_n_keys, group_ranked_parser, group_ranked_order, group_ranked_errors)
from group_ranked_sort_cases import (group_ranked_scalar_cursors, group_ranked_raw_order, group_ranked_array_keys, group_ranked_key_paths)
from group_n_execution_cases import (group_n_runtime_order)
from group_n_cases import (group_n_parser, group_n_initializers, group_n_roots,
                           group_n_values, group_n_evaluation, group_n_bson,
                           group_n_memory, group_n_cursors, group_n_dynamic, group_n_keys, group_n_expression_fields)
from group_bson_cases import group_bson_types
from group_execution_cases import group_execution_expressions, group_execution_boundaries, group_execution_cursors
from group_cases import group_parser, group_numbers, group_constants, group_values, group_counts
from group_lifetime_cases import group_cursors, group_evaluation, group_memory
from group_stddev_cases import (group_stddev_numbers, group_stddev_parser, group_stddev_pipelines,
                                group_stddev_cursors, group_stddev_memory)
from count_cases import (count_parser, count_queries, count_depth, count_uuid_and_driver,
                         count_trials, count_trial_errors, count_exact_depth, count_identifier_depth)
from secondary_aggregate_cases import (secondary_aggregate_hints,
                                       secondary_aggregate_multikey,
                                       secondary_aggregate_lifetimes,
                                       secondary_aggregate_depth,
                                       secondary_aggregate_trials,
                                       secondary_aggregate_trial_mutations,
                                       secondary_aggregate_source_bytes,
                                       secondary_aggregate_sort_mutations)
from conditional_cases import conditional_cases
from comparison_cases import comparison_cases
from query_expression_cases import query_expression_cases
from delete_yield_cases import delete_yield_memory, delete_yield_byte_cap, delete_yield_prior_commits
from delete_drain_cases import delete_timed_drains
from type_expression_cases import type_expression_cases
from array_expression_cases import array_expression_cases
from aggregate_cases import aggregate_cases
from aggregate_transform_cases import aggregate_transform_cases
from aggregate_source_cases import aggregate_source_cases
from aggregate_unwind_cases import aggregate_unwind_cases
from aggregate_sort_cases import aggregate_sort_cases
from cursor_resource_cases import cursor_resource_cases
from cursor_batch_cases import cursor_batch_cases
from cursor_api_cases import cursor_api_cases, cursor_api_precedence_cases
from cursor_api_lifetime_cases import cursor_api_lifetime_cases
from plan_cache_clear_cases import plan_cache_clear_cases, plan_cache_clear_raw_cases
from plan_cache_clear_lifetime_cases import plan_cache_clear_lifetime_cases
from plan_cache_session_cases import plan_cache_session_metadata
from plan_cache_metadata_cases import (plan_cache_deadline_validation, plan_cache_generic_metadata,
                                       plan_cache_duplicate_fields)
from plan_cache_namespace_cases import plan_cache_namespace_cases
from identifier_index_cases import identifier_index_cases
from index_hint_cases import index_hint_cases
from point_plan_cases import point_plan_cases
from index_catalog_cases import index_catalog_cases
from create_index_cases import (create_index_cases, create_index_conflicts, create_index_atomicity,
                                create_index_writes, create_index_limit)
from drop_index_cases import drop_index_cases, drop_index_writes
from ttl_index_cases import ttl_index_definitions, ttl_index_conflicts, ttl_expiration
from secondary_hint_cases import (secondary_hint_cases, secondary_cursor_lifetimes, secondary_cursor_mutations,
                                  secondary_cursor_batches, secondary_cursor_resources)
from secondary_range_cases import (secondary_typed_ranges, secondary_range_order,
                                   secondary_range_mutations, secondary_large_range_keys)
from secondary_nested_range_cases import secondary_nested_ranges, secondary_streaming_ranges
from secondary_merge_resource_cases import secondary_merge_resources, secondary_merge_oversized_keys
from secondary_fallback_cases import secondary_fallback_cases, secondary_fallback_scopes
from secondary_assignment_cases import secondary_assignment_cases, secondary_assignment_mutations
from secondary_predicate_cases import secondary_predicate_cases
from secondary_type_boundary_cases import secondary_type_boundaries
from secondary_predicate_error_cases import secondary_predicate_errors, secondary_scoped_predicate_errors
from secondary_trial_cases import (secondary_trial_cases, secondary_trial_lifetimes, secondary_trial_types,
                                   secondary_trial_continuations, secondary_trial_resources,
                                   secondary_trial_projection_errors, secondary_trial_sorts)
from secondary_compound_cases import (secondary_compound_ranges, secondary_compound_scopes,
                                      secondary_compound_sorts, secondary_compound_mutations,
                                      secondary_merge_lifetimes, secondary_compound_typed_keys,
                                      secondary_merge_boundaries, secondary_compound_large_keys,
                                      secondary_merge_typed_sort)
from identifier_range_cases import identifier_range_cases
from identifier_or_cases import identifier_or_cases
from identifier_branch_filter_cases import identifier_branch_filter_cases
from identifier_trial_cases import identifier_trial_cases, identifier_trial_cardinality_cases
from identifier_membership_cases import identifier_membership_cases
from identifier_cache_cases import identifier_cache_cases
from identifier_trial_resource_cases import identifier_trial_resource_cases, identifier_trial_projection_cases
from sort_cases import sort_cases
from natural_cases import natural_cases
from predicate_cases import predicate_cases
from regex_cases import regex_cases
from raw_bson_string_cases import (raw_bson_string_storage, raw_bson_string_identifiers,
                                   raw_bson_string_values, raw_bson_string_operators,
                                   raw_bson_string_regex, raw_bson_string_safe_errors)


@contextmanager
def process(arguments, **options):
    child = subprocess.Popen(arguments, **options)
    try:
        yield child
    finally:
        child.terminate()
        try:
            child.wait(timeout=10)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait(timeout=10)


def client(address, **options):
    # Conformance includes large BSON and bulk writes on shared debug-build hosts.
    # New-client handshakes also need headroom when those hosts are busy.
    return pymongo.MongoClient(f"mongodb://{address}", directConnection=True, retryWrites=False,
                              serverSelectionTimeoutMS=options.pop('serverSelectionTimeoutMS', 30_000),
                              socketTimeoutMS=options.pop('socketTimeoutMS', 30_000), **options)


def wait_ready(address, child):
    deadline = time.monotonic() + 30
    last_error = None
    while time.monotonic() < deadline:
        if child.poll() is not None:
            raise RuntimeError(f"server exited with status {child.returncode}")
        try:
            with client(address, serverSelectionTimeoutMS=1000, socketTimeoutMS=1000) as connection:
                connection.admin.command("ping")
            return
        except OperationFailure:
            raise
        except PyMongoError as error:
            last_error = error
            time.sleep(0.05)
    raise RuntimeError(f"server at {address} did not become ready: {last_error}")


def outcome(connection, command):
    try:
        result = connection.admin.command(command)
        return {"ok": result["ok"]}
    except OperationFailure as error:
        return {"ok": 0, "code": error.code, "codeName": error.details.get("codeName")}


def protocol_cases(addresses):
    cases = 0
    with client(addresses[0]) as mako, client(addresses[1]) as reference:
        hello = [connection.admin.command("hello") for connection in [mako, reference]]
        for field in ["maxWireVersion", "maxBsonObjectSize", "maxMessageSizeBytes", "maxWriteBatchSize", "isWritablePrimary", "logicalSessionTimeoutMinutes"]:
            assert hello[0][field] == hello[1][field], (field, hello)
            cases += 1
        for command in [
            {"ping": 1},
            {"ping": 1, "comment": "driver compatibility"},
            {"makoNonexistentCommand": 1},
            {"ping": 1, "apiVersion": "2"},
            {"ping": 1, "apiStrict": True},
            {"ping": 1, "apiVersion": "1", "apiStrict": "yes"},
        ]:
            actual, expected = outcome(mako, command), outcome(reference, command)
            assert actual == expected, (command, actual, expected)
            cases += 1
    for address in addresses:
        with client(address, server_api=ServerApi("1", strict=True, deprecation_errors=True)) as connection:
            assert connection.admin.command("ping")["ok"] == 1
            cases += 1
    return cases


def document_cases(addresses):
    summaries = []
    for address in addresses:
        with client(address) as connection:
            database = connection["compatibility"]
            database.command({"create": "documents"})
            collection = database.documents
            rows = [
                {"_id": number, "value": f"value-{number}", "nested": {"array": [1, True, None]}}
                for number in range(6)
            ]
            assert collection.insert_many(rows).inserted_ids == list(range(6))
            assert collection.find_one({"_id": Int64(1)}) == rows[1]
            assert collection.find_one({"_id": 99}) is None
            assert sorted(collection.find({}).batch_size(2), key=lambda row: row["_id"]) == rows
            assert len(list(collection.find({}).limit(3).batch_size(2))) == 3
            assert len(list(collection.find({}).batch_size(0))) == 6
            try:
                collection.insert_one({"_id": Int64(1), "must": "fail"})
                raise AssertionError("duplicate _id succeeded")
            except DuplicateKeyError as error:
                assert error.code == 11000
            try:
                collection.insert_many([{"_id": 100}, {"_id": 1}, {"_id": 101}], ordered=False)
                raise AssertionError("duplicate batch entry succeeded")
            except BulkWriteError as error:
                assert error.details["nInserted"] == 2
                assert [(item["index"], item["code"]) for item in error.details["writeErrors"]] == [(1, 11000)]
            try:
                collection.insert_many([{"_id": 102}, {"_id": 1}, {"_id": 103}], ordered=True)
                raise AssertionError("ordered duplicate batch entry succeeded")
            except BulkWriteError as error:
                assert error.details["nInserted"] == 1
                assert [(item["index"], item["code"]) for item in error.details["writeErrors"]] == [(1, 11000)]
            assert collection.find_one({"_id": 103}) is None
            assert collection.delete_one({"_id": 102}).deleted_count == 1
            assert collection.delete_one({"_id": 100}).deleted_count == 1
            assert collection.delete_one({"_id": 100}).deleted_count == 0
            assert collection.delete_many({"_id": 101}).deleted_count == 1
            rich = {"_id": ObjectId("000000000000000000000001"), "long": Int64(2**60),
                    "decimal": Decimal128("1.250"), "binary": Binary(b"\0\xff", subtype=128),
                    "timestamp": Timestamp(123, 7), "date": datetime(2025, 1, 2),
                    "regex": Regex("a.*", "i")}
            collection.insert_one(rich)
            assert collection.find_one({"_id": rich["_id"]}) == rich
            assert connection.compatibility.missing.find_one({"_id": 1}) is None
            cursor = collection.find({}).batch_size(1)
            next(cursor)
            cursor_id = cursor.cursor_id
            assert cursor_id
            cursor.close()
            try:
                database.command({"getMore": Int64(cursor_id), "collection": "documents"})
                raise AssertionError("killed cursor remained accessible")
            except OperationFailure as error:
                assert error.code == 43
            summaries.append({"documents": len(list(collection.find({}).batch_size(2)))})
    assert summaries[0] == summaries[1]
    return len(summaries)


def boundary_cases(addresses):
    maximum = 16 * 1024 * 1024
    summaries = []
    # Run the reference first so a Mako failure still follows observed behavior.
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.boundaries
            collection = database.full_size
            document = {"_id": 1, "payload": ""}
            document["payload"] = "x" * (maximum - len(BSON.encode(document)))
            assert len(BSON.encode(document)) == maximum
            collection.insert_one(document)
            assert collection.find_one({"_id": 1}) == document
            assert list(collection.find({}).batch_size(100)) == [document]
            # Command-body form needs room for its envelope around the document.
            document["_id"] = 2
            result = database.command({"insert": "full_size", "documents": [document]})
            assert result["n"] == 1
            assert collection.find_one({"_id": 2}) == document
            oversized = {"_id": 3, "payload": document["payload"] + "x"}
            result = database.command({"insert": "full_size", "documents": [oversized]})
            assert result["n"] == 0
            assert result["writeErrors"][0]["code"] == 10334, result
            assert collection.find_one({"_id": 3}) is None
            assert connection.admin.command("ping")["ok"] == 1
            batch_collection = database.large_batches
            for identifier in range(4):
                batch_collection.insert_one({"_id": identifier, "payload": "y" * (9 * 1024 * 1024)})
            batches = []
            response = database.command({"find": "large_batches", "batchSize": 100})
            while True:
                cursor = response["cursor"]
                batch = cursor.get("firstBatch", cursor.get("nextBatch"))
                batches.append([document["_id"] for document in batch])
                assert sum(len(BSON.encode(document)) for document in batch) <= maximum
                if not cursor["id"]:
                    break
                response = database.command({"getMore": Int64(cursor["id"]), "collection": "large_batches", "batchSize": 100})
            assert sorted(identifier for batch in batches for identifier in batch) == list(range(4))
            selected = list(batch_collection.find({"_id": {"$in": [1, 3]}}).batch_size(100))
            assert sorted(row["_id"] for row in selected) == [1, 3]
            assert list(batch_collection.find({"_id": {"$gt": 9}})) == []
            # A server may discover EOF with a final empty getMore batch or
            # close the cursor after looking ahead. Both exhaust the same rows.
            summaries.append({"full_size": len(BSON.encode(document)), "batch_sizes": sorted(len(batch) for batch in batches if batch)})
    assert summaries[0] == summaries[1], summaries
    return len(summaries)


def numeric_identifier_cases(addresses):
    candidates = [
        0, Int64(0), -0.0, Decimal128("-0E-6176"), Decimal128("0E+6111"),
        1, Int64(1), 1.0, Decimal128("1.00"), True, False,
        1.5, Decimal128("1.500"), -1.5, Decimal128("-1.500"),
        1.1, Decimal128("1.1"), Decimal128("1.100000000000000088817841970012523"),
        Int64(2**53), float(2**53), Decimal128(str(2**53)),
        Int64(2**53 + 1), float(2**53 + 1), Decimal128(str(2**53 + 1)),
        Int64(-(2**63)), float(-(2**63)), Decimal128(str(-(2**63))),
        Int64(2**63 - 1), float(2**63 - 1), Decimal128(str(2**63 - 1)),
        Decimal128(str(2**63)), Decimal128("1E-6176"), Decimal128("1E+6111"),
        float.fromhex("0x0.0000000000001p-1022"), Decimal128("5E-324"),
        float("inf"), Decimal128("Infinity"), float("-inf"), Decimal128("-Infinity"),
        float("nan"), float("-nan"), Decimal128("NaN"), Decimal128("sNaN"),
    ]
    summaries = []
    for address in reversed(addresses):
        with client(address) as connection:
            collection = connection.numeric_identifiers.values
            inserted, matches, deleted = [], [], []
            for index, identifier in enumerate(candidates):
                try:
                    collection.insert_one({"_id": identifier, "marker": index})
                    inserted.append(True)
                except DuplicateKeyError:
                    inserted.append(False)
            # Compare stable markers because NaN does not equal itself in Python.
            for identifier in candidates:
                found = collection.find_one({"_id": identifier})
                assert found is not None
                matches.append(found["marker"])
            for identifier in candidates:
                deleted.append(collection.delete_one({"_id": identifier}).deleted_count)
            assert list(collection.find({})) == []
            summaries.append({"inserted": inserted, "matches": matches, "deleted": deleted})
    assert summaries[0] == summaries[1], summaries
    return len(candidates)


def complex_identifier_cases(addresses):
    candidates = [
        {}, {"a": 1}, {"a": Int64(1)}, {"a": 1.0}, {"a": Decimal128("1.0")},
        {"a": 1, "b": 2}, {"b": 2, "a": 1},
        {"a": {"v": 1.5}}, {"a": {"v": Decimal128("1.5")}},
        {"a": [1, 2]}, {"a": [1.0, Int64(2)]}, {"a": {"b": [1, 2]}},
        {"a": Regex("foo", "i")}, {"a.b": 1},
        Code("return x"), Code("return x", {"x": 1}), Code("return x", {"x": 1.0}),
        Code("return x", {"x": [1, 2]}), Code("return x", {"$foo": 1}),
        DBRef("other", ObjectId("000000000000000000000001")),
        {"$ref": "other", "$id": 1}, {"$ref": "other", "$id": 1, "$db": "db"},
        {"$ref": "other", "$id": {"$foo": 1}}, {"a": [{"$ref": "other", "$id": 1}]},
        [1, 2], Regex("foo"), {"$foo": 1}, {"a": {"$foo": 1}}, {"a": [{"$foo": 1}]},
        {"$id": 1, "$ref": "other"}, {"$ref": 1, "$id": 1}, {"$ref": "other"},
        {"$ref": "other", "$id": 1, "$db": 1}, {"x": 1, "$ref": "other", "$id": 1},
        {"$ref": "other", "$id": 1, "other": {"$foo": 1}},
    ]
    summaries = []
    for address in reversed(addresses):
        with client(address) as connection:
            collection = connection.complex_identifiers.values
            inserted, matches, deleted = [], [], []
            for index, identifier in enumerate(candidates):
                try:
                    collection.insert_one({"_id": identifier, "marker": index})
                    inserted.append(0)
                except OperationFailure as error:
                    inserted.append(error.code)
            for identifier, code in zip(candidates, inserted):
                if code not in (0, 11000):
                    continue
                literal = collection.find_one({"_id": identifier})
                explicit = collection.find_one({"_id": {"$eq": identifier}})
                assert literal is not None and explicit is not None
                matches.append((literal["marker"], explicit["marker"]))
            for identifier, code in zip(candidates, inserted):
                if code in (0, 11000):
                    deleted.append(collection.delete_one({"_id": {"$eq": identifier}}).deleted_count)
            assert list(collection.find({})) == []
            summaries.append({"inserted": inserted, "matches": matches, "deleted": deleted})
    assert summaries[0] == summaries[1], summaries
    return len(candidates)


def large_identifier_cases(addresses):
    maximum = 16 * 1024 * 1024
    full = {"_id": "", "marker": 4}
    full["_id"] = "f" * (maximum - len(BSON.encode(full)))
    rows = [
        {"_id": "a" * (1024 * 1024 - 25), "marker": 0},
        {"_id": "b" * (1024 * 1024 - 24), "marker": 1},
        {"_id": {"nested": "x" * (1024 * 1024), "number": 1}, "marker": 2},
        {"_id": Binary(b"x" * (2 * 1024 * 1024)), "marker": 3},
        full,
    ]

    def lookup(collection, document):
        if document["marker"] != 4:
            return collection.find_one({"_id": document["_id"]})
        # PyMongo's find_one rejects this command envelope locally, even for
        # MongoDB. Database.command lets us test the server's wire allowance.
        response = collection.database.command({"find": collection.name,
            "filter": {"_id": document["_id"]}, "limit": 1, "singleBatch": True})
        batch = response["cursor"]["firstBatch"]
        return batch[0] if batch else None

    summaries = []
    for address in reversed(addresses):
        with client(address) as connection:
            collection = connection.large_identifiers.values
            for document in rows:
                collection.insert_one(document)
                found = lookup(collection, document)
                # PyMongo decodes binary subtype 0 as bytes, while the input
                # may be Binary. Compare their exact BSON representation.
                assert found is not None, (address, document["marker"])
                assert BSON.encode(found) == BSON.encode(document), (address, document["marker"])
                try:
                    collection.insert_one(document)
                    raise AssertionError("large duplicate identifier was accepted")
                except DuplicateKeyError as error:
                    assert error.code == 11000
            # Equivalent nested numeric values must find the same digest bucket.
            found = collection.find_one({"_id": {"nested": "x" * (1024 * 1024), "number": Decimal128("1.0")}})
            assert found["marker"] == 2
            markers = sorted(document["marker"] for document in collection.find({}).batch_size(1))
            assert markers == list(range(5))
            for document in rows:
                if document["marker"] == 4:
                    result = collection.database.command({"delete": collection.name,
                        "deletes": [{"q": {"_id": document["_id"]}, "limit": 1}]})
                    assert result["n"] == 1
                else:
                    assert collection.delete_one({"_id": document["_id"]}).deleted_count == 1
                assert lookup(collection, document) is None
            summaries.append(markers)
    assert summaries[0] == summaries[1]
    return len(rows)


def main():
    if not Path("/.dockerenv").exists() and not Path("/run/.containerenv").exists():
        raise RuntimeError("integration tests require a container")
    source = Path(__file__).resolve().parent
    target = Path(os.environ["CARGO_TARGET_DIR"])
    paths = json.loads((target / "mongo-tools/paths.json").read_text())
    results = target / "mongodb-results"
    results.mkdir(exist_ok=True)
    # A failed run must not leave an older passing report as its result.
    (results / "integration.json").unlink(missing_ok=True)
    session_cache_count = session_cache_suite(target / "debug/mako-mongodb", paths["mongod"],
                                             results, client, process, wait_ready)
    record_order_count = record_order_suite(target / "debug/mako-mongodb", paths["mongod"],
                                           results, client, process, wait_ready)
    with tempfile.TemporaryDirectory(prefix="mongodb-compat-") as temporary:
        data = Path(temporary) / "reference"
        data.mkdir()
        with socket.socket() as reservation:
            reservation.bind(("127.0.0.1", 0))
            port = reservation.getsockname()[1]
        with (results / "reference.log").open("w") as reference_log, (results / "mako.log").open("w") as mako_log:
            with process([paths["mongod"], "--dbpath", str(data), "--bind_ip", "127.0.0.1", "--port", str(port), "--nounixsocket"], stdout=reference_log, stderr=subprocess.STDOUT) as reference:
                with process([str(target / "debug/mako-mongodb"), "--bind", "127.0.0.1:0", "--dbpath", str(Path(temporary) / "mako")], stdout=subprocess.PIPE, stderr=mako_log, text=True) as mako:
                    with selectors.DefaultSelector() as selector:
                        selector.register(mako.stdout, selectors.EVENT_READ)
                        if not selector.select(timeout=30):
                            raise RuntimeError("Mako did not report its listen address")
                    line = mako.stdout.readline().strip()
                    if not line.startswith("MAKO_MONGODB_LISTEN="):
                        raise RuntimeError(f"unexpected server output: {line}")
                    addresses = [line.split("=", 1)[1], f"127.0.0.1:{port}"]
                    wait_ready(addresses[0], mako)
                    wait_ready(addresses[1], reference)
                    cold_clock = pipeline_cold_clock_cases(addresses, client)
                    read_deadline_count = (read_deadline_validation(addresses, client)
                                           + read_deadline_execution(addresses, client)
                                           + read_deadline_batches(addresses, client)
                                           + read_deadline_continuations(addresses, client)
                                           + read_deadline_database_listing(addresses, client))
                    read_concern_count = (read_concern_validation(addresses, client)
                                          + read_concern_phases(addresses, client)
                                          + read_concern_raw(addresses, client)
                                          + read_concern_wire(addresses, client)
                                          + read_concern_operations(addresses, client)
                                          + read_concern_cursors(addresses, client))
                    read_preference_count = (read_preference_validation(addresses, client)
                                             + read_preference_phases(addresses, client)
                                             + read_preference_raw(addresses, client)
                                             + read_preference_wire(addresses, client)
                                             + read_preference_cursors(addresses, client))
                    cases = protocol_cases(addresses)
                    explain_count = (explain_envelopes(addresses, client) + explain_find(addresses, client)
                                     + explain_wire(addresses, client) + explain_nested_find(addresses, client)
                                     + explain_sort(addresses, client) + explain_sort_options(addresses, client)
                                     + explain_sort_paths(addresses, client) + explain_sort_bounds(addresses, client)
                                     + explain_point_forms(addresses, client) + explain_point_values(addresses, client)
                                     + explain_index_points(addresses, client) + explain_identifier_ranges(addresses, client)
                                     + explain_identifier_values(addresses, client))
                    idle_connections = connection_idle_cases(addresses, client)
                    document_checks = document_cases(addresses)
                    boundary_checks = boundary_cases(addresses)
                    numeric_identifiers = numeric_identifier_cases(addresses)
                    compression_count = (compression_captured_frames(addresses, client)
                                         + compression_negotiation(addresses, client)
                                         + compression_pymongo(addresses, client)
                                         + compression_limits(addresses, client)
                                         + compression_operations(addresses, client)
                                         + compression_malformed_transport(addresses, client)
                                         + compression_large_batches(addresses, client))
                    wire_bson_count = (wire_bson_structure(addresses, client)
                                       + wire_bson_envelopes(addresses, client)
                                       + wire_bson_limits(addresses, client)
                                       + wire_bson_comments(addresses, client))
                    legacy_bson_count = (legacy_bson_storage(addresses, client)
                                         + legacy_bson_queries(addresses, client)
                                         + legacy_bson_expressions(addresses, client)
                                         + legacy_bson_regexes(addresses, client)
                                         + legacy_bson_indexes(addresses, client)
                                         + legacy_bson_regex_expressions(addresses, client))
                    raw_field_name_count = (raw_field_names(addresses, client)
                                            + raw_field_name_identity(addresses, client)
                                            + raw_field_name_paths(addresses, client))
                    complex_identifiers = complex_identifier_cases(addresses)
                    large_identifiers = large_identifier_cases(addresses)
                    catalog_scenarios = catalog_cases(addresses, client)
                    database_scenarios = database_drop_cases(addresses, client)
                    predicates = query_cases(addresses, client)
                    typed_predicates = predicate_cases(addresses, client)
                    regexes = regex_cases(addresses, client)
                    projections = projection_cases(addresses, client)
                    positional = positional_cases(addresses, client)
                    updates = update_cases(addresses, client)
                    write_replies = (write_reply_limits(addresses, client)
                                     + write_reply_truncation(addresses, client)
                                     + write_reply_query_context(addresses, client)
                                     + write_reply_query_truncation(addresses, client))
                    find_errors = (find_error_context(addresses, client)
                                   + find_error_bounds(addresses, client)
                                   + find_error_plans(addresses, client)
                                   + find_error_cache(addresses, client)
                                   + aggregate_error_plans(addresses, client)
                                   + aggregate_error_cache(addresses, client)
                                   + find_error_plan_bounds(addresses, client)
                                   + secondary_expression_trials(addresses, client))
                    automatic_sorts = (find_error_auto_sort(addresses, client)
                                       + automatic_sort_single(addresses, client)
                                       + automatic_sort_errors(addresses, client)
                                       + automatic_sort_lifetimes(addresses, client)
                                       + automatic_sort_hide_pending(addresses, client)
                                       + automatic_sort_catalog(addresses, client)
                                       + automatic_sort_bounds(addresses, client))
                    index_modifications = (index_modify_visibility(addresses, client)
                                           + index_modify_phases(addresses, client)
                                           + index_modify_selections(addresses, client)
                                           + index_modify_ttl(addresses, client)
                                           + index_modify_cursors(addresses, client)
                                           + index_modify_mixed(addresses, client)
                                           + index_sort_trials(addresses, client))
                    index_unique = (index_unique_options(addresses, client)
                                    + index_unique_writes(addresses, client)
                                    + index_unique_phases(addresses, client)
                                    + index_unique_deltas(addresses, client)
                                    + index_unique_creations(addresses, client)
                                    + index_unique_cursors(addresses, client)
                                    + index_unique_violations(addresses, client)
                                    + index_unique_conflicts(addresses, client)
                                    + index_unique_numerics(addresses, client)
                                    + index_unique_resources(addresses, client))
                    schema_keywords = (schema_keyword_parsers(addresses, client)
                                             + schema_keyword_values(addresses, client)
                                             + schema_keyword_contexts(addresses, client)
                                             + schema_keyword_edges(addresses, client))
                    schema_precedence_checks = (schema_precedence(addresses, client)
                                             + schema_semantic_precedence(addresses, client))
                    schema_duplicate_checks = (schema_duplicates(addresses, client))
                    schema_duplicate_context_checks = (schema_duplicate_contexts(addresses, client))
                    index_partial_checks = (index_partial_options(addresses, client)
                                            + index_partial_writes(addresses, client)
                                            + index_partial_conflicts(addresses, client)
                                            + index_partial_edges(addresses, client)
                                            + index_partial_phases(addresses, client)
                                            + index_parallel_arrays(addresses, client))
                    index_partial_plan_checks = (index_partial_plans(addresses, client)
                                            + index_partial_plan_paths(addresses, client)
                                            + index_partial_plan_trials(addresses, client)
                                            + index_partial_plan_lifetimes(addresses, client)
                                            + index_partial_plan_errors(addresses, client)
                                            + index_partial_plan_cache(addresses, client)
                                            + index_partial_plan_replans(addresses, client)
                                            + index_partial_plan_compound(addresses, client)
                                            + index_partial_plan_cardinality(addresses, client)
                                            + index_partial_plan_resources(addresses, client))
                    collection_validation = (collection_validator_options(addresses, client)
                                             + collection_validator_phases(addresses, client)
                                             + collection_validator_writes(addresses, client)
                                             + collection_validator_errors(addresses, client))
                    automatic_sparse = (automatic_sparse_selection(addresses, client)
                                        + automatic_sparse_predicates(addresses, client)
                                        + automatic_sparse_duplicates(addresses, client)
                                        + automatic_sparse_api_reads(addresses, client)
                                        + automatic_sparse_api_counts(addresses, client)
                                        + automatic_sparse_api_create(addresses, client))
                    read_collations = (read_collation_parser(addresses, client)
                                       + read_collation_phases(addresses, client)
                                       + read_collation_binary(addresses, client))
                    hint_diagnostics_count = (hint_diagnostics(addresses, client)
                                              + hint_diagnostic_normalization(addresses, client)
                                              + hint_diagnostic_values(addresses, client)
                                              + hint_diagnostic_options(addresses, client)
                                              + hint_diagnostic_catalog(addresses, client)
                                              + automatic_sort_hint_errors(addresses, client))
                    distincts = (distinct_commands(addresses, client)
                                 + distinct_indexes(addresses, client)
                                 + distinct_numeric_updates(addresses, client)
                                 + distinct_paths(addresses, client)
                                 + distinct_validation(addresses, client)
                                 + distinct_response_limits(addresses, client)
                                 + distinct_query_plans(addresses, client))
                    find_modify_count = (find_modify_commands(addresses, client)
                                         + find_modify_phases(addresses, client)
                                         + find_modify_selection(addresses, client)
                                         + find_modify_diagnostics(addresses, client)
                                         + find_modify_field_order(addresses, client))
                    update_let_count = (update_command_let(addresses, client)
                                        + binding_error_contexts(addresses, client))
                    upsert_progress_count = upsert_unrelated_write_progress(addresses, client)
                    statement_write_count = (statement_hints(addresses, client)
                                             + statement_options(addresses, client)
                                             + statement_scans(addresses, client))
                    write_envelope_count = (write_envelopes(addresses, client)
                                            + write_envelope_phases(addresses, client)
                                            + write_acknowledgment(addresses, client)
                                            + insert_envelopes(addresses, client)
                                            + write_controls(addresses, client)
                                            + write_ack_resources(addresses, client)
                                            + write_duplicate_resources(addresses, client))
                    shared_concern_count = (shared_write_concerns(addresses, client)
                                            + shared_write_concern_phases(addresses, client)
                                            + concern_provenance(addresses, client)
                                            + shared_concern_order(addresses, client))
                    ddl_concern_count = (ddl_write_concerns(addresses, client)
                                         + ddl_concern_phases(addresses, client)
                                         + ddl_envelope_order(addresses, client)
                                         + ddl_rename_catalog(addresses, client))
                    database_listing_count = (database_listing(addresses, client)
                                              + database_listing_phases(addresses, client)
                                              + database_listing_lifecycle(addresses, client)
                                              + database_listing_envelope(addresses, client))
                    database_stats_count = (database_stats(addresses, client)
                                            + database_stats_phases(addresses, client)
                                            + database_stats_lifecycle(addresses, client))
                    collection_stats_count = (collection_stats(addresses, client)
                                              + collection_stats_phases(addresses, client)
                                              + collection_stats_lifecycle(addresses, client))
                    data_size_count = (data_size(addresses, client)
                                       + data_size_phases(addresses, client)
                                       + data_size_ranges(addresses, client)
                                       + data_size_lifecycle(addresses, client)
                                       + data_size_records(addresses, client))
                    session_metadata_count = (session_metadata(addresses, client)
                                              + session_phases(addresses, client)
                                              + session_cursors(addresses, client)
                                              + session_options(addresses, client))
                    bulk_write_count = (bulk_write_commands(addresses, client)
                                        + bulk_write_phases(addresses, client)
                                        + bulk_write_edges(addresses, client)
                                        + bulk_write_constant_queries(addresses, client)
                                        + bulk_write_cursor_boundaries(addresses, client)
                                        + bulk_write_result_limits(addresses, client)
                                        + bulk_write_reply_sizes(addresses, client)
                                        + bulk_write_oversized_results(addresses, client)
                                        + bulk_multi_hints(addresses, client)
                                        + bulk_multi_scans(addresses, client)
                                        + bulk_multi_arithmetic(addresses, client)
                                        + bulk_multi_delete_memory(addresses, client)
                                        + bulk_multi_delete_byte_cap(addresses, client)
                                        + bulk_multi_delete_prior_commits(addresses, client)
                                        + bulk_multi_delete_timed_drains(addresses, client))
                    constant_false = (query_constant_false_diagnostics(addresses, client)
                                      + query_constant_false_evaluation(addresses, client))
                    arithmetic = arithmetic_cases(addresses, client)
                    fields = field_update_cases(addresses, client)
                    arrays = array_update_cases(addresses, client)
                    filters = array_filter_cases(addresses, client)
                    pipelines = cold_clock + pipeline_update_cases(addresses, client)
                    timestamp_writes = (timestamp_write_cases(addresses, client)
                                        + timestamp_write_concurrency(addresses, client)
                                        + timestamp_context_cases(addresses, client))
                    insert_growth = (insert_growth_cases(addresses, client)
                                     + insert_growth_updates(addresses, client)
                                     + insert_growth_reads(addresses, client))
                    wire_depth = (wire_depth_cases(addresses, client)
                                  + wire_depth_envelopes(addresses, client))
                    identifier_depth = identifier_depth_cases(addresses, client)
                    secondary_depth = (secondary_depth_cases(addresses, client)
                                       + secondary_depth_cursors(addresses, client))
                    secondary_aggregates = (secondary_aggregate_hints(addresses, client)
                                            + secondary_aggregate_multikey(addresses, client)
                                            + secondary_aggregate_lifetimes(addresses, client)
                                            + secondary_aggregate_depth(addresses, client)
                                            + secondary_aggregate_trials(addresses, client)
                                            + secondary_aggregate_trial_mutations(addresses, client)
                                            + secondary_aggregate_source_bytes(addresses, client)
                                            + secondary_aggregate_sort_mutations(addresses, client))
                    groups = (group_parser(addresses, client) + group_numbers(addresses, client)
                              + group_deviation_payloads(addresses, client)
                              + group_constants(addresses, client) + group_values(addresses, client)
                              + group_counts(addresses, client) + group_cursors(addresses, client)
                              + group_evaluation(addresses, client) + group_memory(addresses, client)
                              + group_bson_types(addresses, client)
                              + group_stddev_numbers(addresses, client) + group_stddev_parser(addresses, client)
                              + group_stddev_pipelines(addresses, client) + group_stddev_cursors(addresses, client)
                              + group_stddev_memory(addresses, client)
                              + group_execution_expressions(addresses, client)
                              + group_execution_boundaries(addresses, client)
                              + group_execution_cursors(addresses, client)
                              + group_n_parser(addresses, client) + group_n_initializers(addresses, client)
                              + group_n_roots(addresses, client) + group_n_values(addresses, client)
                              + group_n_evaluation(addresses, client) + group_n_bson(addresses, client)
                              + group_n_memory(addresses, client) + group_n_cursors(addresses, client)
                              + group_n_dynamic(addresses, client) + group_n_keys(addresses, client)
                              + group_n_expression_fields(addresses, client)
                              + group_minmax_ties(addresses, client)
                              + group_minmax_parser(addresses, client)
                              + group_minmax_initializers(addresses, client)
                              + group_minmax_roots(addresses, client)
                              + group_minmax_values(addresses, client)
                              + group_minmax_evaluation(addresses, client)
                              + group_minmax_bson(addresses, client)
                              + group_minmax_memory(addresses, client)
                              + group_minmax_cursors(addresses, client)
                              + group_minmax_dynamic(addresses, client)
                              + group_minmax_keys(addresses, client)
                              + group_minmax_raw_order(addresses, client)
                              + group_minmax_error_order(addresses, client)
                              + group_ranked_n_initializers(addresses, client)
                              + group_ranked_n_roots(addresses, client)
                              + group_ranked_n_values(addresses, client)
                              + group_ranked_n_evaluation(addresses, client)
                              + group_ranked_n_bson(addresses, client)
                              + group_ranked_n_memory(addresses, client)
                              + group_ranked_n_cursors(addresses, client)
                              + group_ranked_n_dynamic(addresses, client)
                              + group_ranked_n_keys(addresses, client)
                              + group_ranked_parser(addresses, client)
                              + group_ranked_order(addresses, client)
                              + group_ranked_errors(addresses, client)
                              + group_ranked_scalar_cursors(addresses, client)
                              + group_ranked_raw_order(addresses, client)
                              + group_ranked_array_keys(addresses, client)
                              + group_ranked_key_paths(addresses, client)
                              + group_quantile_parser(addresses, client)
                              + group_quantile_values(addresses, client)
                              + group_quantile_compression(addresses, client)
                              + group_quantile_evaluation(addresses, client)
                              + group_quantile_bson(addresses, client)
                              + group_quantile_cursors(addresses, client)
                              + group_n_runtime_order(addresses, client))
                    counts = (count_parser(addresses, client) + count_queries(addresses, client)
                              + count_depth(addresses, client) + count_uuid_and_driver(addresses, client)
                              + count_trials(addresses, client) + count_trial_errors(addresses, client)
                              + count_exact_depth(addresses, client) + count_identifier_depth(addresses, client))
                    conditionals = conditional_cases(addresses, client)
                    comparisons = comparison_cases(addresses, client)
                    query_expressions = query_expression_cases(addresses, client)
                    delete_yields = (delete_yield_memory(addresses, client)
                                     + delete_yield_byte_cap(addresses, client)
                                     + delete_yield_prior_commits(addresses, client)
                                     + delete_timed_drains(addresses, client))
                    type_expressions = type_expression_cases(addresses, client)
                    array_expressions = array_expression_cases(addresses, client)
                    array_expressions += array_arities(addresses, client)
                    sort_array_expressions = (expression_sort_array_parser(addresses, client)
                                              + expression_sort_array_directions(addresses, client)
                                              + expression_sort_array_paths_parser(addresses, client)
                                              + expression_sort_array_order(addresses, client)
                                              + expression_sort_array_values(addresses, client)
                                              + expression_sort_array_ordering(addresses, client)
                                              + expression_sort_array_ties(addresses, client)
                                              + expression_sort_array_folding(addresses, client)
                                              + expression_sort_array_raw(addresses, client)
                                              + expression_sort_array_resources(addresses, client)
                                              + expression_sort_array_exact_sizes(addresses, client)
                                              + expression_sort_array_scopes(addresses, client)
                                              + expression_sort_array_updates(addresses, client)
                                              + expression_sort_array_command_bindings(addresses, client)
                                              + expression_sort_array_composition(addresses, client)
                                              + expression_sort_array_cursors(addresses, client))
                    string_expressions = (expression_string_parser(addresses, client)
                                          + expression_string_values(addresses, client)
                                          + expression_string_order(addresses, client)
                                          + expression_string_optimization(addresses, client)
                                          + expression_string_bindings(addresses, client)
                                          + expression_string_pruning(addresses, client)
                                          + expression_string_arity(addresses, client)
                                          + expression_string_raw(addresses, client)
                                          + expression_string_resources(addresses, client)
                                          + expression_string_scopes(addresses, client)
                                          + expression_string_updates(addresses, client)
                                          + expression_string_composition(addresses, client)
                                          + expression_string_boundaries(addresses, client)
                                          + expression_string_position_parser(addresses, client)
                                          + expression_string_position_values(addresses, client)
                                          + expression_string_position_unicode(addresses, client)
                                          + expression_string_position_order(addresses, client)
                                          + expression_string_position_optimization(addresses, client)
                                          + expression_string_position_pruning(addresses, client)
                                          + expression_string_position_initializers(addresses, client)
                                          + expression_string_position_raw(addresses, client)
                                          + expression_string_position_scopes(addresses, client)
                                          + expression_string_position_updates(addresses, client)
                                          + expression_string_position_composition(addresses, client)
                                          + expression_string_position_resources(addresses, client)
                                          + expression_trim_parser(addresses, client)
                                          + expression_trim_values(addresses, client)
                                          + expression_trim_order(addresses, client)
                                          + expression_trim_optimization(addresses, client)
                                          + expression_trim_initializers(addresses, client)
                                          + expression_trim_unicode(addresses, client)
                                          + expression_trim_limits(addresses, client)
                                          + expression_trim_raw(addresses, client)
                                          + expression_trim_scopes(addresses, client)
                                          + expression_trim_updates(addresses, client)
                                          + expression_trim_composition(addresses, client)
                                          + expression_trim_resources(addresses, client)
                                          + expression_replace_one_parser(addresses, client)
                                          + expression_replace_one_values(addresses, client)
                                          + expression_replace_one_unicode(addresses, client)
                                          + expression_replace_one_order(addresses, client)
                                          + expression_replace_one_optimization(addresses, client)
                                          + expression_replace_one_initializers(addresses, client)
                                          + expression_replace_one_nested(addresses, client)
                                          + expression_replace_one_raw(addresses, client)
                                          + expression_replace_one_scopes(addresses, client)
                                          + expression_replace_one_updates(addresses, client)
                                          + expression_replace_one_composition(addresses, client)
                                          + expression_replace_one_resources(addresses, client)
                                          + expression_replace_all_parser(addresses, client)
                                          + expression_replace_all_values(addresses, client)
                                          + expression_replace_all_unicode(addresses, client)
                                          + expression_replace_all_order(addresses, client)
                                          + expression_replace_all_optimization(addresses, client)
                                          + expression_replace_all_initializers(addresses, client)
                                          + expression_replace_all_nested(addresses, client)
                                          + expression_replace_all_raw(addresses, client)
                                          + expression_replace_all_scopes(addresses, client)
                                          + expression_replace_all_updates(addresses, client)
                                          + expression_replace_all_composition(addresses, client)
                                          + expression_replace_all_resources(addresses, client)
                                          + expression_replace_all_bytes(addresses, client)
                                          + expression_replace_all_buffer_limits(addresses, client)
                                          + expression_replace_all_generated_bytes(addresses, client)
                                          + expression_regex_parser(addresses, client)
                                          + expression_regex_values(addresses, client)
                                          + expression_regex_matches(addresses, client)
                                          + expression_regex_order(addresses, client)
                                          + expression_regex_optimization(addresses, client)
                                          + expression_regex_raw(addresses, client)
                                          + expression_regex_scopes(addresses, client)
                                          + expression_regex_updates(addresses, client)
                                          + expression_regex_nested(addresses, client)
                                          + expression_regex_resources(addresses, client)
                                          + expression_regex_capture_limits(addresses, client)
                                          + regex_utf8_inputs(addresses, client)
                                          + expression_sqrt_parser(addresses, client)
                                          + expression_sqrt_values(addresses, client)
                                          + expression_sqrt_precision(addresses, client)
                                          + expression_sqrt_optimization(addresses, client)
                                          + expression_sqrt_legacy(addresses, client)
                                          + expression_sqrt_updates(addresses, client)
                                          + expression_sqrt_unary_nulls(addresses, client)
                                          + expression_sqrt_regex_bindings(addresses, client)
                                          + expression_cast_fixtures(addresses, client)
                                          + expression_cast_parser(addresses, client)
                                          + expression_cast_optimization(addresses, client)
                                          + expression_cast_scopes(addresses, client)
                                          + expression_cast_updates(addresses, client)
                                          + expression_cast_resources(addresses, client)
                                          + expression_cast_input_resources(addresses, client)
                                          + expression_cast_cursor_resources(addresses, client))
                    raw_strings = (raw_bson_string_storage(addresses, client)
                                   + raw_bson_string_identifiers(addresses, client)
                                   + raw_bson_string_values(addresses, client)
                                   + raw_bson_string_operators(addresses, client)
                                   + raw_bson_string_regex(addresses, client))
                    raw_string_safety = raw_bson_string_safe_errors(addresses, client)
                    planner_expressions = (expression_planner_depth(addresses, client)
                                           + expression_planner_operators(addresses, client)
                                           + expression_planner_phase(addresses, client)
                                           + expression_planner_queries(addresses, client)
                                           + expression_planner_precedence(addresses, client)
                                           + expression_planner_byte_size(addresses, client)
                                           + expression_planner_byte_order(addresses, client)
                                           + expression_planner_byte_exact(addresses, client)
                                           + expression_planner_byte_projection(addresses, client))
                    zip_expressions = (expression_zip_parser(addresses, client)
                                       + expression_zip_order(addresses, client)
                                       + expression_zip_values(addresses, client)
                                       + expression_zip_defaults(addresses, client)
                                       + expression_zip_folding(addresses, client)
                                       + expression_zip_missing(addresses, client)
                                       + expression_zip_updates(addresses, client)
                                       + expression_zip_command_bindings(addresses, client)
                                       + expression_zip_composition(addresses, client)
                                       + expression_zip_cursors(addresses, client)
                                       + expression_zip_pipeline(addresses, client)
                                       + expression_zip_raw(addresses, client)
                                       + expression_zip_missing_sets(addresses, client)
                                       + expression_zip_group_missing(addresses, client)
                                       + expression_zip_memory(addresses, client)
                                       + expression_zip_constant_memory(addresses, client)
                                       + expression_zip_scan_memory(addresses, client))
                    iteration_expressions = (expression_iteration_parser(addresses, client)
                                             + expression_iteration_names(addresses, client)
                                             + expression_iteration_parse_order(addresses, client)
                                             + expression_iteration_values(addresses, client)
                                             + expression_iteration_scope(addresses, client)
                                             + expression_iteration_order(addresses, client)
                                             + expression_iteration_folding(addresses, client)
                                             + expression_iteration_limits_argument(addresses, client)
                                             + expression_iteration_api(addresses, client)
                                             + expression_iteration_updates(addresses, client)
                                             + expression_iteration_command_bindings(addresses, client)
                                             + expression_iteration_composition(addresses, client)
                                             + expression_iteration_cursors(addresses, client)
                                             + expression_iteration_api_commands(addresses, client)
                                             + expression_iteration_raw(addresses, client)
                                             + expression_iteration_memory(addresses, client)
                                             + expression_iteration_depth(addresses, client)
                                             + expression_iteration_depth_backoff(addresses, client))
                    let_expressions = (expression_let_parser(addresses, client)
                                       + expression_let_names(addresses, client)
                                       + expression_let_parse_order(addresses, client)
                                       + expression_let_scope(addresses, client)
                                       + expression_let_order(addresses, client)
                                       + expression_let_folding(addresses, client)
                                       + expression_let_variables(addresses, client)
                                       + expression_let_values(addresses, client)
                                       + expression_let_unused(addresses, client)
                                       + expression_let_classification(addresses, client)
                                       + expression_let_execution(addresses, client)
                                       + expression_let_lowering(addresses, client)
                                       + expression_let_initializers(addresses, client)
                                       + expression_let_initializer_reuse(addresses, client)
                                       + expression_let_updates(addresses, client)
                                       + expression_let_command_bindings(addresses, client)
                                       + expression_let_composition(addresses, client)
                                       + expression_let_cursors(addresses, client)
                                       + expression_let_operators(addresses, client)
                                       + expression_let_reachability(addresses, client)
                                       + expression_let_raw(addresses, client)
                                       + expression_let_limits(addresses, client)
                                       + expression_let_shared(addresses, client)
                                       + expression_let_depth(addresses, client))
                    field_expressions = (expression_field_parser(addresses, client)
                                         + expression_field_keys(addresses, client)
                                         + expression_field_unknown_children(addresses, client)
                                         + expression_field_values(addresses, client)
                                         + expression_field_order(addresses, client)
                                         + expression_field_folding(addresses, client)
                                         + expression_field_mutations(addresses, client)
                                         + expression_field_raw(addresses, client)
                                         + expression_field_raw_literals(addresses, client)
                                         + expression_field_updates(addresses, client)
                                         + expression_field_variables(addresses, client)
                                         + expression_field_composition(addresses, client)
                                         + expression_field_cursors(addresses, client)
                                         + expression_field_shared(addresses, client)
                                         + expression_field_depth(addresses, client)
                                         + expression_field_limits(addresses, client))
                    conversion_expressions = (expression_conversion_parser(addresses, client)
                                              + expression_conversion_values(addresses, client)
                                              + expression_conversion_shapes(addresses, client)
                                              + expression_conversion_computed(addresses, client)
                                              + expression_conversion_folding(addresses, client)
                                              + expression_conversion_roundtrip(addresses, client)
                                              + expression_conversion_raw(addresses, client)
                                              + expression_conversion_null_composition(addresses, client)
                                              + expression_conversion_updates(addresses, client)
                                              + expression_conversion_variables(addresses, client)
                                              + expression_conversion_composition(addresses, client)
                                              + expression_conversion_cursors(addresses, client)
                                              + expression_conversion_shared(addresses, client)
                                              + expression_conversion_depth(addresses, client)
                                              + expression_conversion_limits(addresses, client))
                    lookup_expressions = (expression_lookup_parser(addresses, client)
                                          + expression_lookup_truth(addresses, client)
                                          + expression_lookup_membership(addresses, client)
                                          + expression_lookup_bounds(addresses, client)
                                          + expression_lookup_spans(addresses, client)
                                          + expression_lookup_order(addresses, client)
                                          + expression_lookup_folding(addresses, client)
                                          + expression_lookup_raw(addresses, client)
                                          + expression_lookup_updates(addresses, client)
                                          + expression_lookup_variables(addresses, client)
                                          + expression_lookup_composition(addresses, client)
                                          + expression_lookup_cursors(addresses, client)
                                          + expression_lookup_shared(addresses, client)
                                          + expression_lookup_large_cache(addresses, client))
                    set_expressions = (expression_set_parser(addresses, client)
                                       + expression_set_values(addresses, client)
                                       + expression_set_order(addresses, client)
                                       + expression_set_folding(addresses, client)
                                       + expression_set_execution(addresses, client)
                                       + expression_set_nested(addresses, client)
                                       + expression_set_matches(addresses, client)
                                       + expression_set_write_plans(addresses, client)
                                       + aggregate_point_rewrites(addresses, client)
                                       + aggregate_point_values(addresses, client)
                                       + list_commands_envelopes(addresses, client)
                                       + list_commands_wire(addresses, client)
                                       + expression_set_updates(addresses, client)
                                       + expression_set_variables(addresses, client)
                                       + expression_set_group_keys(addresses, client)
                                       + expression_set_limits(addresses, client)
                                       + expression_set_shared(addresses, client))
                    find_variables = (find_let_parser(addresses, client)
                                      + find_let_precedence(addresses, client)
                                      + find_let_queries(addresses, client)
                                      + find_let_cursors(addresses, client))
                    sequence_expressions = (expression_sequence_parser(addresses, client)
                                            + expression_sequence_values(addresses, client)
                                            + expression_sequence_order(addresses, client)
                                            + expression_sequence_spans(addresses, client)
                                            + expression_sequence_optimization(addresses, client)
                                            + expression_sequence_range_order(addresses, client)
                                            + expression_sequence_folding(addresses, client)
                                            + expression_sequence_array_order(addresses, client)
                                            + expression_sequence_group_composition(addresses, client)
                                            + expression_sequence_updates(addresses, client)
                                            + expression_sequence_composition(addresses, client)
                                            + expression_sequence_variables(addresses, client)
                                            + expression_sequence_concat_limits(addresses, client)
                                            + expression_sequence_range_limits(addresses, client)
                                            + expression_sequence_object_limits(addresses, client)
                                            + expression_sequence_shared_intermediates(addresses, client)
                                            + expression_sequence_cached_limits(addresses, client))
                    measure_expressions = (expression_measure_parser(addresses, client)
                                           + expression_measure_values(addresses, client)
                                           + expression_measure_groups(addresses, client)
                                           + expression_measure_optimization(addresses, client)
                                           + expression_measure_group_composition(addresses, client)
                                           + expression_measure_updates(addresses, client)
                                           + expression_measure_composition(addresses, client)
                                           + expression_measure_variables(addresses, client)
                                           + expression_measure_shared_intermediates(addresses, client)
                                           + expression_measure_resources(addresses, client)
                                           + expression_measure_depth(addresses, client)
                                           + expression_measure_size_boundaries(addresses, client)
                                           + expression_measure_raw_types(addresses, client)
                                           + expression_measure_cached_depth(addresses, client)
                                           + expression_measure_documents(addresses, client))
                    literal_binary = expression_literal_binary_cases(addresses, client)
                    intermediate_cleanup = expression_intermediate_cleanup_cases(addresses[0], client)
                    bitwise_expressions = (expression_bitwise_parser(addresses, client)
                                           + expression_bitwise_values(addresses, client)
                                           + expression_bitwise_groups(addresses, client)
                                           + expression_bitwise_optimization(addresses, client)
                                           + expression_bitwise_group_composition(addresses, client)
                                           + expression_bitwise_updates(addresses, client)
                                           + expression_bitwise_composition(addresses, client)
                                           + expression_bitwise_variables(addresses, client)
                                           + expression_bitwise_shared_intermediates(addresses, client)
                                           + expression_bitwise_pairs(addresses, client)
                                           + expression_bitwise_vectors(addresses, client)
                                           + expression_bitwise_folding(addresses, client)
                                           + expression_bitwise_group_execution(addresses, client))
                    round_expressions = (expression_round_parser(addresses, client)
                                         + expression_mod_values(addresses, client)
                                         + expression_round_values(addresses, client)
                                         + expression_mod_precision(addresses, client)
                                         + expression_round_precision(addresses, client)
                                         + expression_round_default(addresses, client)
                                         + expression_round_order(addresses, client)
                                         + expression_round_optimization(addresses, client)
                                         + expression_round_updates(addresses, client)
                                         + expression_round_composition(addresses, client)
                                         + expression_round_variables(addresses, client)
                                         + expression_round_group_context(addresses, client)
                                         + expression_round_shared_intermediates(addresses, client))
                    unary_expressions = (expression_unary_parser(addresses, client)
                                         + expression_unary_values(addresses, client)
                                         + expression_unary_groups(addresses, client)
                                         + expression_unary_precision(addresses, client)
                                         + expression_unary_optimization(addresses, client)
                                         + expression_unary_group_composition(addresses, client)
                                         + expression_unary_updates(addresses, client)
                                         + expression_unary_composition(addresses, client)
                                         + expression_unary_variables(addresses, client)
                                         + expression_unary_shared_intermediates(addresses, client))
                    binary_expressions = (expression_binary_parser(addresses, client)
                                          + expression_binary_values(addresses, client)
                                          + expression_binary_precision(addresses, client)
                                          + expression_binary_nan_payloads(addresses, client)
                                          + expression_binary_order(addresses, client)
                                          + expression_binary_optimization(addresses, client)
                                          + expression_binary_updates(addresses, client)
                                          + expression_binary_composition(addresses, client)
                                          + expression_binary_variables(addresses, client))
                    math_expressions = (expression_math_parser(addresses, client)
                                        + expression_math_values(addresses, client)
                                        + expression_math_groups(addresses, client)
                                        + expression_math_group_values(addresses, client)
                                        + expression_math_group_order(addresses, client)
                                        + expression_math_optimization(addresses, client)
                                        + expression_math_updates(addresses, client)
                                        + expression_math_composition(addresses, client)
                                        + expression_math_variables(addresses, client)
                                        + expression_math_nan_payloads(addresses, client))
                    merge_expressions = (expression_merge_parser(addresses, client)
                                         + expression_merge_values(addresses, client)
                                         + expression_merge_evaluation(addresses, client)
                                         + expression_merge_updates(addresses, client)
                                         + expression_merge_composition(addresses, client)
                                         + expression_merge_bson(addresses, client)
                                         + expression_merge_variables(addresses, client)
                                         + expression_merge_memory(addresses, client))
                    n_expressions = (expression_n_parser(addresses, client)
                                     + expression_n_bounds(addresses, client)
                                     + expression_n_values(addresses, client)
                                     + expression_n_evaluation(addresses, client)
                                     + expression_n_updates(addresses, client)
                                     + expression_n_renames(addresses, client)
                                     + expression_n_variables(addresses, client)
                                     + expression_n_bson(addresses, client)
                                     + expression_n_memory(addresses, client))
                    expression_contexts = (expression_search_meta_reads(addresses, client)
                                           + expression_search_meta_commands(addresses, client))
                    accumulator_expressions = (expression_accumulator_parser(addresses, client)
                                               + expression_accumulator_values(addresses, client)
                                               + expression_accumulator_optimization(addresses, client)
                                               + expression_accumulator_evaluation(addresses, client)
                                               + expression_accumulator_updates(addresses, client)
                                               + expression_accumulator_composition(addresses, client)
                                               + expression_accumulator_variables(addresses, client))
                    quantile_expressions = (expression_quantile_parser(addresses, client)
                                            + expression_quantile_values(addresses, client)
                                            + expression_quantile_selection(addresses, client)
                                            + expression_quantile_updates(addresses, client)
                                            + expression_quantile_evaluation(addresses, client)
                                            + expression_quantile_variables(addresses, client)
                                            + expression_quantile_scalar_bson(addresses, client)
                                            + expression_quantile_large_arrays(addresses, client)
                                            + expression_quantile_composition(addresses, client)
                                            + expression_quantile_renames(addresses, client))
                    constant_queries = (query_constants(addresses, client)
                                        + query_constant_optimizers(addresses, client))
                    aggregations = (aggregate_cases(addresses, client)
                                    + expression_object(addresses, client)
                                    + logarithm_values(addresses, client)
                                    + logarithm_parser(addresses, client)
                                    + facet_logarithm_rotation(addresses, client)
                                    + logarithm_bases(addresses, client)
                                    + logarithm_precision(addresses, client)
                                    + logarithm_contexts(addresses, client)
                                    + logarithm_signaling(addresses, client)
                                    + logarithm_updates(addresses, client)
                                    + exponential_values(addresses, client)
                                    + exponential_parser(addresses, client)
                                    + power_bases(addresses, client)
                                    + exponential_precision(addresses, client)
                                    + exponential_contexts(addresses, client)
                                    + power_integers(addresses, client)
                                    + power_signals(addresses, client)
                                    + power_orders(addresses, client)
                                    + exponential_updates(addresses, client)
                                    + trigonometric_values(addresses, client)
                                    + trigonometric_parser(addresses, client)
                                    + atan2_bases(addresses, client)
                                    + trigonometric_precision(addresses, client)
                                    + trigonometric_contexts(addresses, client)
                                    + atan2_signals(addresses, client)
                                    + atan2_orders(addresses, client)
                                    + trigonometric_updates(addresses, client)
                                    + atan2_null_contexts(addresses, client)
                                    + date_part_values(addresses, client)
                                    + date_part_timezones(addresses, client)
                                    + date_part_parser(addresses, client)
                                    + date_part_contexts(addresses, client)
                                    + date_part_updates(addresses, client)
                                    + date_part_options(addresses, client)
                                    + date_part_null_contexts(addresses, client)
                                    + date_part_parse_orders(addresses, client)
                                    + date_from_parts_values(addresses, client)
                                    + date_from_parts_parser(addresses, client)
                                    + date_from_parts_timezones(addresses, client)
                                    + date_from_parts_precision(addresses, client)
                                    + date_from_parts_contexts(addresses, client)
                                    + date_from_parts_updates(addresses, client)
                                    + date_from_parts_boundaries(addresses, client)
                                    + date_from_parts_parse_orders(addresses, client)
                                    + date_from_parts_options(addresses, client)
                                    + date_from_string_values(addresses, client)
                                    + date_from_string_parser(addresses, client)
                                    + date_from_string_formats(addresses, client)
                                    + date_from_string_timezones(addresses, client)
                                    + date_from_string_options(addresses, client)
                                    + date_from_string_boundaries(addresses, client)
                                    + date_from_string_contexts(addresses, client)
                                    + date_from_string_updates(addresses, client)
                                    + date_from_string_raw(addresses, client)
                                    + date_from_string_symbols(addresses, client)
                                    + date_to_string_values(addresses, client)
                                    + date_to_string_parser(addresses, client)
                                    + date_to_string_formats(addresses, client)
                                    + date_to_string_timezones(addresses, client)
                                    + date_to_string_options(addresses, client)
                                    + date_to_string_contexts(addresses, client)
                                    + date_to_string_raw(addresses, client)
                                    + date_to_string_updates(addresses, client)
                                    + date_to_string_boundaries(addresses, client)
                                    + date_to_string_precision(addresses, client)
                                    + date_arithmetic_values(addresses, client)
                                    + date_arithmetic_parser(addresses, client)
                                    + date_arithmetic_amounts(addresses, client)
                                    + date_arithmetic_boundaries(addresses, client)
                                    + date_arithmetic_calendars(addresses, client)
                                    + date_arithmetic_timezones(addresses, client)
                                    + date_arithmetic_contexts(addresses, client)
                                    + date_arithmetic_options(addresses, client)
                                    + date_arithmetic_raw(addresses, client)
                                    + date_arithmetic_updates(addresses, client)
                                    + date_diff_values(addresses, client)
                                    + date_diff_parser(addresses, client)
                                    + date_diff_options(addresses, client)
                                    + date_diff_calendars(addresses, client)
                                    + date_diff_timezones(addresses, client)
                                    + date_diff_weeks(addresses, client)
                                    + date_diff_contexts(addresses, client)
                                    + date_diff_raw(addresses, client)
                                    + date_diff_updates(addresses, client)
                                    + date_trunc_values(addresses, client)
                                    + date_trunc_bins(addresses, client)
                                    + date_trunc_boundaries(addresses, client)
                                    + date_trunc_timezones(addresses, client)
                                    + date_trunc_weeks(addresses, client)
                                    + date_trunc_parser(addresses, client)
                                    + date_trunc_options(addresses, client)
                                    + date_trunc_contexts(addresses, client)
                                    + date_trunc_raw(addresses, client)
                                    + date_trunc_updates(addresses, client)
                                    + hashed_index_values(addresses, client)
                                    + hashed_index_numeric(addresses, client)
                                    + hashed_index_parser(addresses, client)
                                    + hashed_index_contexts(addresses, client)
                                    + hashed_index_raw(addresses, client)
                                    + hashed_index_boundaries(addresses, client)
                                    + hashed_index_updates(addresses, client)
                                    + view_creations(addresses, client)
                                    + view_cursors(addresses, client)
                                    + view_catalog(addresses, client)
                                    + view_reads(addresses, client)
                                    + view_phases(addresses, client)
                                    + random_parser(addresses, client)
                                    + random_values(addresses, client)
                                    + random_lookups(addresses, client)
                                    + random_contexts(addresses, client)
                                    + random_updates(addresses, client)
                                    + view_queries(addresses, client)
                                    + view_find_options(addresses, client)
                                    + view_scopes(addresses, client)
                                    + view_builtin_plans(addresses, client)
                                    + facet_memory(addresses, client)
                                    + replace_diagnostics(addresses, client)
                                    + facet_rotation(addresses, client)
                                    + facet_pause(addresses, client)
                                    + facet_stage_cases(addresses, client)
                                    + facet_contexts(addresses, client)
                                    + facet_length(addresses, client)
                                    + facet_validation_cases(addresses, client)
                                    + cardinality_validation(addresses, client)
                                    + bucket_values(addresses, client)
                                    + lookup_trial(addresses, client)
                                    + lookup_trial_cursor_pins(addresses, client)
                                    + lookup_trial_stream(addresses, client)
                                    + bucket_stage_cases(addresses, client)
                                    + bucket_shapes(addresses, client)
                                    + bucket_contexts(addresses, client)
                                    + switch_context(addresses, client)
                                    + bucket_validation(addresses, client)
                                    + bucket_length(addresses, client)
                                    + documents_lifetimes(addresses, client)
                                    + sort_by_count_cases(addresses, client)
                                    + sort_by_count_contexts(addresses, client)
                                    + documents_source_cases(addresses, client)
                                    + group_context_execution(addresses, client)
                                    + field_path_hints(addresses, client)
                                    + lookup_envelopes(addresses, client)
                                    + lookup_equality(addresses, client)
                                    + lookup_pipelines(addresses, client)
                                    + lookup_intermediates(addresses, client)
                                    + lookup_uncorrelated_cache(addresses, client)
                                    + lookup_cache_scope(addresses, client)
                                    + lookup_cache_prefix(addresses, client)
                                    + lookup_cache_dependencies(addresses, client)
                                    + lookup_local_keys(addresses, client)
                                    + lookup_local_key_plans(addresses, client)
                                    + lookup_missing_foreign(addresses, client)
                                    + lookup_outer_changes(addresses, client)
                                    + lookup_foreign_pins(addresses, client)
                                    + lookup_foreign_strategies(addresses, client)
                                    + lookup_index_pins(addresses, client)
                                    + lookup_limits(addresses, client)
                                    + lookup_output_boundaries(addresses, client)
                                    + lookup_array_limits(addresses, client)
                                    + lookup_unwind_stream(addresses, client)
                                    + lookup_unwind_shapes(addresses, client)
                                    + lookup_unwind_resources(addresses, client)
                                    + lookup_unwind_pins(addresses, client)
                                    + lookup_unwind_visibility(addresses, client)
                                    + lookup_unwind_matches(addresses, client)
                                    + lookup_match_guards(addresses, client)
                                    + aggregate_let_parser(addresses, client)
                                    + aggregate_let_precedence(addresses, client)
                                    + aggregate_let_pipeline(addresses, client)
                                    + aggregate_let_cursors(addresses, client))
                    aggregate_transforms = aggregate_transform_cases(addresses, client)
                    aggregate_sources = aggregate_source_cases(addresses, client)
                    aggregate_unwinds = aggregate_unwind_cases(addresses, client)
                    aggregate_sorts = aggregate_sort_cases(addresses, client)
                    cursor_resources = cursor_resource_cases(addresses, client)
                    cursor_batches = cursor_batch_cases(addresses, client)
                    cursor_apis = cursor_api_cases(addresses, client)
                    cursor_apis += cursor_api_precedence_cases(addresses, client)
                    cursor_apis += cursor_api_lifetime_cases(addresses, client)
                    cache_clears = plan_cache_clear_cases(addresses, client)
                    cache_clears += plan_cache_clear_raw_cases(addresses, client)
                    cache_clears += plan_cache_clear_lifetime_cases(addresses, client)
                    cache_clears += plan_cache_session_metadata(addresses, client)
                    cache_clears += (plan_cache_deadline_validation(addresses, client)
                                     + plan_cache_generic_metadata(addresses, client)
                                     + plan_cache_duplicate_fields(addresses, client))
                    cache_clears += plan_cache_namespace_cases(addresses, client)
                    identifier_indexes = identifier_index_cases(addresses, client)
                    index_hints = index_hint_cases(addresses, client)
                    point_plans = point_plan_cases(addresses, client)
                    index_catalogs = index_catalog_cases(addresses, client)
                    index_creates = (create_index_cases(addresses, client)
                                     + create_index_conflicts(addresses, client)
                                     + create_index_atomicity(addresses, client)
                                     + create_index_writes(addresses, client)
                                     + create_index_limit(addresses, client))
                    index_drops = drop_index_cases(addresses, client) + drop_index_writes(addresses, client)
                    ttl_indexes = (ttl_index_definitions(addresses, client)
                                   + ttl_index_conflicts(addresses, client)
                                   + ttl_expiration(addresses, client))
                    secondary_hints = (secondary_hint_cases(addresses, client)
                                       + secondary_cursor_lifetimes(addresses, client)
                                       + secondary_cursor_mutations(addresses, client)
                                       + secondary_cursor_batches(addresses, client)
                                       + secondary_cursor_resources(addresses, client))
                    secondary_ranges = (secondary_typed_ranges(addresses, client)
                                        + secondary_range_order(addresses, client)
                                        + secondary_range_mutations(addresses, client)
                                        + secondary_large_range_keys(addresses, client)
                                        + secondary_nested_ranges(addresses, client)
                                        + secondary_streaming_ranges(addresses, client))
                    secondary_compound = (secondary_compound_ranges(addresses, client)
                                          + secondary_compound_scopes(addresses, client)
                                          + secondary_compound_sorts(addresses, client)
                                          + secondary_compound_mutations(addresses, client)
                                          + secondary_merge_lifetimes(addresses, client)
                                          + secondary_compound_typed_keys(addresses, client)
                                          + secondary_merge_boundaries(addresses, client)
                                          + secondary_compound_large_keys(addresses, client)
                                          + secondary_merge_typed_sort(addresses, client))
                    secondary_trials = (secondary_trial_cases(addresses, client)
                                        + secondary_trial_lifetimes(addresses, client)
                                        + secondary_trial_types(addresses, client)
                                        + secondary_trial_continuations(addresses, client)
                                        + secondary_trial_resources(addresses, client)
                                        + secondary_trial_projection_errors(addresses, client)
                                        + secondary_trial_sorts(addresses, client))
                    secondary_predicates = (secondary_predicate_cases(addresses, client)
                                            + secondary_type_boundaries(addresses, client)
                                            + secondary_predicate_errors(addresses, client)
                                            + secondary_scoped_predicate_errors(addresses, client))
                    secondary_assignments = (secondary_assignment_cases(addresses, client)
                                             + secondary_assignment_mutations(addresses, client))
                    secondary_fallback = (secondary_fallback_cases(addresses, client)
                                          + secondary_fallback_scopes(addresses, client))
                    secondary_merge_storage = (secondary_merge_resources(addresses, client)
                                               + secondary_merge_oversized_keys(addresses, client))
                    identifier_ranges = identifier_range_cases(addresses, client)
                    identifier_ors = identifier_or_cases(addresses, client)
                    identifier_branch_filters = identifier_branch_filter_cases(addresses, client)
                    identifier_trials = identifier_trial_cases(addresses, client)
                    identifier_trials += identifier_trial_cardinality_cases(addresses, client)
                    identifier_memberships = identifier_membership_cases(addresses, client)
                    identifier_caches = identifier_cache_cases(addresses, client)
                    identifier_trial_resources = identifier_trial_resource_cases(addresses, client)
                    identifier_trial_resources += identifier_trial_projection_cases(addresses, client)
                    sorts = sort_cases(addresses, client)
                    natural = natural_cases(addresses, client)
                    node_project = Path(paths["node_project"])
                    drivers = sorted(path.name for path in source.glob("*driver.mjs"))
                    for driver in drivers:
                        shutil.copy2(source / driver, node_project / driver)
                        subprocess.run([paths["node"], str(node_project / driver), json.dumps(addresses)], check=True)
                    report = {"reference": "MongoDB 8.0.38", "python_driver": pymongo.version,
                              "python_protocol_cases": cases, "python_document_scenarios": document_checks,
                              "python_boundary_scenarios": boundary_checks,
                              "python_numeric_identifiers": numeric_identifiers,
                              "python_complex_identifiers": complex_identifiers,
                              "python_large_identifiers": large_identifiers,
                              "python_catalog_scenarios": catalog_scenarios,
                              "python_database_drop_scenarios": database_scenarios,
                              "python_query_cases": predicates,
                              "python_type_mod_bit_cases": typed_predicates,
                              "python_regex_cases": regexes,
                              "python_projection_cases": projections,
                              "python_explain_cases": explain_count,
                              "python_positional_cases": positional,
                              "python_update_cases": updates,
                              "python_write_reply_cases": write_replies,
                              "python_find_error_cases": find_errors,
                              "python_automatic_sort_cases": automatic_sorts,
                              "python_index_modify_cases": index_modifications,
                              "python_index_unique_cases": index_unique,
                              "python_collection_validation_cases": collection_validation,
                              "python_schema_keyword_cases": schema_keywords,
                              "python_schema_precedence_cases": schema_precedence_checks,
                              "python_schema_duplicate_cases": schema_duplicate_checks,
                              "python_schema_duplicate_context_cases": schema_duplicate_context_checks,
                              "python_index_partial_cases": index_partial_checks,
                              "python_index_partial_plan_cases": index_partial_plan_checks,
                              "python_automatic_sparse_cases": automatic_sparse,
                              "python_read_collation_cases": read_collations,
                              "python_hint_diagnostic_cases": hint_diagnostics_count,
                              "python_distinct_cases": distincts,
                              "python_find_modify_cases": find_modify_count,
                              "python_update_command_let_cases": update_let_count,
                              "python_bulk_write_cases": bulk_write_count,
                              "python_statement_write_cases": statement_write_count,
                              "python_upsert_progress_cases": upsert_progress_count,
                              "python_write_envelope_cases": write_envelope_count,
                              "python_shared_concern_cases": shared_concern_count,
                              "python_ddl_concern_cases": ddl_concern_count,
                              "python_database_listing_cases": database_listing_count,
                              "python_database_stats_cases": database_stats_count,
                              "python_collection_stats_cases": collection_stats_count,
                              "python_data_size_cases": data_size_count,
                              "python_session_metadata_cases": session_metadata_count,
                              "python_session_cache_cases": session_cache_count,
                              "python_record_order_cases": record_order_count,
                              "python_read_deadline_cases": read_deadline_count,
                              "python_read_concern_cases": read_concern_count,
                              "python_read_preference_cases": read_preference_count,
                              "python_compression_cases": compression_count,
                              "python_wire_bson_cases": wire_bson_count,
                              "python_legacy_bson_cases": legacy_bson_count,
                              "python_raw_field_name_cases": raw_field_name_count,
                              "python_query_constant_false_cases": constant_false,
                              "python_arithmetic_cases": arithmetic,
                              "python_field_update_cases": fields,
                              "python_array_update_cases": arrays,
                              "python_array_filter_cases": filters,
                              "python_pipeline_update_cases": pipelines,
                              "python_timestamp_write_cases": timestamp_writes,
                              "python_insert_growth_cases": insert_growth,
                              "python_wire_depth_cases": wire_depth,
                              "python_identifier_depth_cases": identifier_depth,
                              "python_secondary_depth_cases": secondary_depth,
                              "python_secondary_aggregate_cases": secondary_aggregates,
                              "python_count_cases": counts,
                              "python_group_cases": groups,
                              "python_conditional_cases": conditionals,
                              "python_comparison_cases": comparisons,
                              "python_query_expression_cases": query_expressions,
                              "python_delete_yield_cases": delete_yields,
                              "python_type_expression_cases": type_expressions,
                              "python_array_expression_cases": array_expressions,
                              "python_connection_idle_cases": idle_connections,
                              "python_quantile_expression_cases": quantile_expressions,
                              "python_accumulator_expression_cases": accumulator_expressions,
                              "python_n_expression_cases": n_expressions,
                              "python_merge_expression_cases": merge_expressions,
                              "python_math_expression_cases": math_expressions,
                              "python_binary_expression_cases": binary_expressions,
                              "python_sequence_expression_cases": sequence_expressions,
                              "python_set_expression_cases": set_expressions,
                              "python_lookup_expression_cases": lookup_expressions,
                              "python_let_expression_cases": let_expressions,
                              "python_iteration_expression_cases": iteration_expressions,
                              "python_zip_expression_cases": zip_expressions,
                              "python_sort_array_expression_cases": sort_array_expressions,
                              "python_string_expression_cases": string_expressions,
                              "python_raw_string_cases": raw_strings,
                              "python_raw_string_safety_cases": raw_string_safety,
                              "python_planner_expression_cases": planner_expressions,
                              "python_field_expression_cases": field_expressions,
                              "python_conversion_expression_cases": conversion_expressions,
                              "python_find_let_cases": find_variables,
                              "python_measure_expression_cases": measure_expressions,
                              "python_literal_binary_cases": literal_binary,
                              "python_intermediate_cleanup_cases": intermediate_cleanup,
                              "python_bitwise_expression_cases": bitwise_expressions,
                              "python_round_expression_cases": round_expressions,
                              "python_unary_expression_cases": unary_expressions,
                              "python_expression_context_cases": expression_contexts,
                              "python_constant_query_cases": constant_queries,
                              "python_aggregate_cases": aggregations,
                              "python_aggregate_transform_cases": aggregate_transforms,
                              "python_aggregate_source_cases": aggregate_sources,
                              "python_aggregate_unwind_cases": aggregate_unwinds,
                              "python_aggregate_sort_cases": aggregate_sorts,
                              "python_cursor_resource_cases": cursor_resources,
                              "python_cursor_batch_cases": cursor_batches,
                              "python_cursor_api_cases": cursor_apis,
                              "python_plan_cache_clear_cases": cache_clears,
                              "python_identifier_index_cases": identifier_indexes,
                              "python_index_hint_cases": index_hints,
                              "python_point_plan_cases": point_plans,
                              "python_index_catalog_cases": index_catalogs,
                              "python_create_index_cases": index_creates,
                              "python_drop_index_cases": index_drops,
                              "python_ttl_index_cases": ttl_indexes,
                              "python_secondary_hint_cases": secondary_hints,
                              "python_secondary_range_cases": secondary_ranges,
                              "python_secondary_compound_cases": secondary_compound,
                              "python_secondary_merge_resource_cases": secondary_merge_storage,
                              "python_secondary_fallback_cases": secondary_fallback,
                              "python_secondary_assignment_cases": secondary_assignments,
                              "python_secondary_trial_cases": secondary_trials,
                              "python_secondary_predicate_cases": secondary_predicates,
                              "python_identifier_range_cases": identifier_ranges,
                              "python_identifier_or_cases": identifier_ors,
                              "python_identifier_branch_filter_cases": identifier_branch_filters,
                              "python_identifier_trial_cases": identifier_trials,
                              "python_identifier_membership_cases": identifier_memberships,
                              "python_identifier_cache_cases": identifier_caches,
                              "python_identifier_trial_resource_cases": identifier_trial_resources,
                              "python_sort_cases": sorts,
                              "python_natural_cases": natural,
                              "node_driver": "7.7.0", "node_index_partial_plan_scenarios": 1, "node_index_partial_scenarios": 1, "node_schema_keyword_scenarios": 1, "node_collection_validation_scenarios": 1, "node_index_unique_scenarios": 1, "node_index_modify_scenarios": 1, "node_random_scenarios": 1, "node_view_scenarios": 1, "node_date_arithmetic_scenarios": 1, "node_date_diff_scenarios": 1, "node_date_trunc_scenarios": 1, "node_hashed_index_scenarios": 1, "node_date_to_string_scenarios": 1, "node_date_from_string_scenarios": 1, "node_date_from_parts_scenarios": 1, "node_date_parts_scenarios": 1, "node_trigonometric_scenarios": 1, "node_count_scenarios": 1, "node_facet_scenarios": 1, "node_logarithm_scenarios": 1, "node_exponential_scenarios": 1, "node_explain_scenarios": 1, "node_index_scenarios": 4, "node_group_scenarios": 35, "node_write_reply_scenarios": 1, "node_find_error_scenarios": 1, "node_automatic_sort_scenarios": 1, "node_automatic_sparse_scenarios": 1, "node_read_collation_scenarios": 1, "node_distinct_scenarios": 1, "node_find_modify_scenarios": 1, "node_bulk_write_scenarios": 1, "node_statement_write_scenarios": 1, "node_write_envelope_scenarios": 1, "node_shared_concern_scenarios": 1, "node_ddl_concern_scenarios": 1, "node_database_listing_scenarios": 1, "node_database_stats_scenarios": 1, "node_collection_stats_scenarios": 1, "node_data_size_scenarios": 1, "node_session_scenarios": 1, "node_transaction_command_scenarios": 1, "node_connection_diagnostic_scenarios": 1, "node_operation_scenarios": 1, "node_read_deadline_scenarios": 1, "node_read_concern_scenarios": 1, "node_read_preference_scenarios": 1, "node_compression_scenarios": 1, "status": "passed",
                              "scope": "protocol, API validation, persistent CRUD subset, query predicates and expressions, projections, sorting, natural scans, pagination, cursor batch parsing and byte limits, concurrent cursor resources, update operators and pipelines, aggregate scans, transforms, filters, count, unwind, sort and group stages with basic, statistical, bounded N, ranked and quantile accumulators, find and aggregation command variables, lexical expression variables, BSON round trips, byte boundaries, identifiers and persistent ordered identifier traversal, hints and shortcut eligibility, database and collection lifecycle, catalog filters and cursors, ready identifier index listings and UUID resolution, typed identifier ranges, sorted and sequential range branch cursors, exact spillable record histories, identifier branch key and document filters, owned merge rows"}
                    (results / "integration.json").write_text(json.dumps(report, indent=2) + "\n")
                    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
