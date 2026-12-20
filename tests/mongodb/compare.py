#!/usr/bin/env python3
"""Run selected live driver comparisons in disposable local databases."""
import argparse
import json
import os
from pathlib import Path

from connection_diagnostic_cases import connection_diagnostics
from live_comparisons import compare, node_driver, shared_node_drivers, worker_count
from integration import (PARTITIONS, independent_suites, aggregate_sort_cases, bucket_auto_cases, bucket_stage_cases,
                         coll_stats_stage_cases, collection_stats, database_hash_cases, data_size,
                         collection_stats_lifecycle, collection_stats_phases, database_stats,
                         count_builtin_clocks, count_builtin_plans,
                         distinct_paths, distinct_validation, distinct_response_limits,
                         update_cases, array_update_cases, positional_cases,
                         find_modify_selection, find_modify_diagnostics, find_modify_field_order,
                         update_command_let, binding_error_contexts, bulk_write_commands, bulk_write_phases,
                         statement_hints, statement_options, statement_scans, write_envelopes, write_envelope_phases,
                         write_acknowledgment, write_controls, timestamp_write_cases, pipeline_update_cases,
                         collection_validator_writes, index_unique_writes, index_partial_writes,
                         database_stats_lifecycle, database_stats_phases,
                         explain_envelopes, explain_find, explain_wire, explain_nested_find,
                         explain_sort, explain_sort_options, explain_sort_paths, explain_sort_bounds,
                         explain_point_forms, explain_point_values, explain_index_points,
                         explain_identifier_ranges, explain_identifier_values, index_secondary_explain,
                         index_multikey_explain, index_secondary_explain_error,
                         documents_source_cases, facet_stage_cases, filemd5_cases, fill_cases, graph_lookup,
                         gridfs_cases, index_merge_explain, kill_all_sessions, list_commands_envelopes,
                         list_commands_wire, lookup_envelopes, lookup_pipelines,
                         merge_cases, metadata_cases, moving_average_cases, out_cases,
                         range_window_cases, redact_cases, sample_cases,
                         server_parameters, shift_cases, startup_options, union_with, window_cases,
                         window_calculus_cases, window_covariance_cases, window_ranked_cases,
                         window_selection_cases, window_statistics_cases,
                         read_concern_validation, read_concern_phases, read_concern_raw,
                         read_concern_wire, read_concern_operations, read_concern_cursors,
                         shared_write_concerns, shared_write_concern_phases,
                         shared_concern_order, concern_provenance, ddl_write_concerns,
                         ddl_concern_phases)
from group_ranked_cases import group_ranked_parser, group_ranked_order, group_ranked_errors
from group_ranked_sort_cases import group_ranked_array_keys, group_ranked_key_paths
from sort_ties_cases import sort_ties_cases
from conversion_types_cases import conversion_types_cases
from conversion_errors_cases import conversion_errors_cases
from densify_cases import densify_cases, densify_resources
from validate_metadata_cases import validate_metadata_cases
from validate_cases import validate_cases
from catalog_stage_cases import catalog_stage_cases
from index_stats_cases import index_stats_cases
from index_hashed_definition_cases import index_hashed_definition
from plan_cache_stats_cases import plan_cache_stats_cases
from plan_cache_session_cases import plan_cache_session_metadata
from index_partial_plan_cache_cases import index_partial_plan_cache
from plan_cache_filters_cases import plan_cache_filters_cases
from query_sources_cases import query_sources_cases
from query_controls_cases import query_controls_cases
from deployment_stages_cases import deployment_stages_cases
from search_indexes_cases import search_indexes_cases
from geo_predicates_cases import geo_predicates_cases
from geo_indexes_cases import geo_indexes_cases
from near_find_cases import near_find_cases
from geo_near_cases import geo_near_cases
from near_commands_cases import near_commands_cases
from near_options_cases import near_options_cases
from text_indexes_cases import text_indexes_cases
from text_catalog_cases import text_catalog_cases
from text_query_cases import text_query_cases
from text_languages_cases import text_languages_cases
from text_options_cases import text_options_cases
from text_aggregate_cases import text_aggregate_cases
from text_commands_cases import text_commands_cases
from text_explain_cases import text_explain_cases
from replica_commands_cases import replica_commands_cases
from router_commands_cases import router_commands_cases
from deployment_wire_cases import deployment_wire_cases
from sharding_commands_cases import sharding_commands_cases
from commit_quorum_cases import commit_quorum_cases
from reindex_cases import reindex_cases
from compaction_cases import compaction_cases
from backup_commands_cases import backup_commands_cases
from server_admin_cases import server_admin_cases
from server_status_cases import server_status_cases
from split_vector_cases import split_vector_cases
from gated_commands_cases import gated_commands_cases
from dbcheck_cases import dbcheck_cases
from dbcheck import dbcheck_scans
from cluster_parameters_cases import cluster_parameters_cases
from feature_commands_cases import feature_commands_cases
from capped_collections_cases import capped_collections_cases
from capped_conversion_cases import capped_conversion_cases
from profiler_cases import profiler_cases
from role_commands_cases import role_commands_cases
from user_commands_cases import user_commands_cases
from authentication_cases import authentication_cases
from apply_ops_cases import apply_ops_cases
from javascript_cases import javascript_cases
from js_accumulator_cases import js_accumulator_cases
from map_reduce_cases import map_reduce_cases
from tailable_cases import tailable_cases
from wildcard_indexes_cases import wildcard_indexes_cases
from wildcard_reads_cases import wildcard_reads_cases
from return_keys_cases import return_keys_cases
from find_sort_ties_cases import find_sort_ties_cases
from record_ids_cases import record_ids_cases
from competing_sorts_cases import competing_sorts_cases
from find_metadata_cases import find_metadata_cases
from aggregate_metadata_cases import aggregate_metadata_cases
from collation_options_cases import collation_options_cases
from collation_reads_cases import collation_reads_cases
from collation_commands_cases import collation_commands_cases
from collation_raw_cases import collation_raw_cases
from collation_writes_cases import collation_writes_cases
from collation_indexes_cases import collation_indexes_cases
from collation_index_reads_cases import collation_index_reads_cases
from collation_index_keys_cases import collation_index_keys_cases
from collation_collections_cases import collation_collections_cases
from collation_defaults_cases import collation_defaults_cases
from collation_identifiers_cases import collation_identifiers_cases
from insert_reservations_cases import insert_reservations_cases
from identifier_options_cases import identifier_options_cases
from collation_views_cases import collation_views_cases
from collation_view_reads_cases import collation_view_reads_cases
from collation_joins_cases import collation_joins_cases
from membership_hints_cases import membership_hints_cases
from collation_map_reduce_cases import collation_map_reduce_cases
from collation_outputs_cases import collation_outputs_cases
from collation_plan_cache_cases import collation_plan_cache_cases
from clustered_collections_cases import clustered_collections_cases
from clustered_indexes_cases import clustered_indexes_cases
from storage_catalog_cases import storage_catalog_cases
from clustered_reads_cases import clustered_reads_cases
from clustered_record_ids_cases import clustered_record_ids_cases
from clustered_conversion_cases import clustered_conversion_cases
from clustered_writes_cases import clustered_writes_cases
from clustered_tailable_cases import clustered_tailable_cases
from clustered_explain_cases import clustered_explain_cases
from clustered_bounds_cases import clustered_bounds_cases
from clustered_metrics_cases import clustered_metrics_cases
from explain_count_cases import explain_count_cases
from explain_distinct_cases import explain_distinct_cases
from explain_trials_cases import explain_trials_cases
from explain_writes_cases import explain_writes_cases
from explain_write_sorts_cases import explain_write_sorts_cases
from write_selection_cases import write_selection_cases
from explain_write_options_cases import explain_write_options_cases
from explain_aggregate_cases import explain_aggregate_cases
from explain_aggregate_sorts_cases import explain_aggregate_sorts_cases
from explain_aggregate_stages_cases import explain_aggregate_stages_cases
from explain_aggregate_options_cases import explain_aggregate_options_cases
from explain_documents_cases import explain_documents_cases
from explain_sources_cases import explain_sources_cases
from explain_views_cases import explain_views_cases
from explain_aggregate_pairs_cases import explain_aggregate_pairs_cases
from explain_point_collations_cases import explain_point_collations_cases
from explain_group_stages_cases import explain_group_stages_cases
from explain_groups_cases import explain_groups_cases
from explain_group_distinct_cases import explain_group_distinct_cases
from group_distinct_cases import group_distinct_cases
from explain_view_reads_cases import explain_view_reads_cases
from distinct_path_expression_cases import distinct_path_expression_cases
from explain_group_trials_cases import explain_group_trials_cases
from explain_map_reduce_cases import explain_map_reduce_cases
from explain_point_projections_cases import explain_point_projections_cases
from explain_clustered_trials_cases import explain_clustered_trials_cases
from explain_collation_bounds_cases import explain_collation_bounds_cases
from explain_find_scans_cases import explain_find_scans_cases
from explain_find_natural_cases import explain_find_natural_cases
from explain_find_trials_cases import explain_find_trials_cases
from explain_find_sorts_cases import explain_find_sorts_cases
from explain_count_collations_cases import explain_count_collations_cases
from explain_facets_cases import explain_facets_cases
from explain_graph_lookup_cases import explain_graph_lookup_cases
from explain_union_cases import explain_union_cases
from join_pages_cases import join_pages_cases
from explain_lookup_cases import explain_lookup_cases
from explain_expression_indexes_cases import explain_expression_indexes_cases
from explain_native_lookup_cases import explain_native_lookup_cases
from lookup_join_results_cases import lookup_join_results_cases
from explain_bucket_stages_cases import explain_bucket_stages_cases
from explain_redact_filters_cases import explain_redact_filters_cases
from explain_densify_cases import explain_densify_cases
from explain_index_predicates_cases import explain_index_predicates_cases
from explain_windows_cases import explain_windows_cases
from explain_fill_cases import explain_fill_cases
from window_demand_cases import window_demand_cases
from explain_cursor_batches_cases import explain_cursor_batches_cases
from explain_aggregate_text_cases import explain_aggregate_text_cases
from explain_text_or_cases import explain_text_or_cases
from explain_proximity_cases import explain_proximity_cases
from explain_search_commands_cases import explain_search_commands_cases
from explain_geo_indexes_cases import explain_geo_indexes_cases
from geo_index_results_cases import geo_index_results_cases
from timeseries_catalog_cases import timeseries_catalog_cases
from timeseries_changes_cases import timeseries_changes_cases
from timeseries_diagnostics_cases import timeseries_diagnostics_cases
from timeseries_unpack_cases import timeseries_unpack_cases
from timeseries_measurements_cases import timeseries_measurements_cases
from timeseries_reads_cases import timeseries_reads_cases
from timeseries_indexes_cases import timeseries_indexes_cases
from timeseries_index_changes_cases import timeseries_index_changes_cases
from timeseries_partial_indexes_cases import timeseries_partial_indexes_cases
from timeseries_updates_cases import timeseries_updates_cases
from timeseries_deletes_cases import timeseries_deletes_cases
from timeseries_bulk_cases import timeseries_bulk_cases
from timeseries_geo_indexes_cases import timeseries_geo_indexes_cases
from timeseries_geo_near_cases import timeseries_geo_near_cases
from timeseries_geo_reads_cases import timeseries_geo_reads_cases
from timeseries_counts_cases import timeseries_counts_cases
from timeseries_stats_cases import timeseries_stats_cases
from collection_counters_cases import collection_counters_cases
from timeseries_output_cases import timeseries_output_cases
from explain_timeseries_cases import explain_timeseries_cases
from timeseries_interop_cases import timeseries_interop_cases
from timeseries_index_builds_cases import timeseries_index_builds_cases
from text_or_results_cases import text_or_results_cases
from hint_diagnostic_cases import hint_diagnostics
from hint_diagnostic_edge_cases import (
    hint_diagnostic_normalization, hint_diagnostic_values,
    hint_diagnostic_options, hint_diagnostic_catalog,
)
from read_collation_cases import read_collation_parser, read_collation_phases, read_collation_binary
from tailable_runtime_cases import tailable_runtime
from exhaust_cases import exhaust_cases
from natural_cases import natural_cases
from view_find_options_cases import view_find_options
from view_builtin_plan_cases import view_builtin_plans
from view_catalog_cases import view_catalog
from view_creation_cases import view_creations
from view_cursor_cases import view_cursors
from view_phase_cases import view_phases
from view_query_cases import view_queries
from view_read_cases import view_reads
from view_scope_cases import view_scopes
from read_deadline_cases import read_deadline_validation
from read_deadline_runtime_cases import read_deadline_continuations
from server_lifecycle import server_lifecycle
from plan_cache_clear_cases import plan_cache_clear_cases, plan_cache_clear_raw_cases
from plan_cache_clear_lifetime_cases import plan_cache_clear_lifetime_cases
from plan_cache_namespace_cases import plan_cache_namespace_cases
from plan_cache_metadata_cases import (plan_cache_deadline_validation, plan_cache_generic_metadata,
                                       plan_cache_duplicate_fields)
from count_cases import (count_queries, count_parser, count_depth, count_trials, count_uuid_and_driver,
                         count_trial_errors, count_exact_depth, count_identifier_depth)
from automatic_sparse_api_cases import automatic_sparse_api_counts
from distinct_cases import distinct_commands, distinct_indexes, distinct_numeric_updates
from distinct_query_cases import distinct_query_plans
from find_modify_cases import find_modify_commands, find_modify_phases
from expression_cast_resource_cases import (expression_cast_resources, expression_cast_input_resources,
                                            expression_cast_cursor_resources)
from expression_cast_cases import (expression_cast_fixtures, expression_cast_parser, expression_cast_optimization,
                                   expression_cast_scopes, expression_cast_updates)
from expression_quantile_cases import expression_quantile_parser, expression_quantile_values
from group_quantile_cases import group_quantile_parser, group_quantile_values
from expression_n_cases import expression_n_bounds, expression_n_parser, expression_n_values
from group_n_cases import group_n_initializers, group_n_parser, group_n_values
from date_arithmetic_value_cases import date_arithmetic_values
from date_arithmetic_calendar_cases import date_arithmetic_calendars
from session_interrupt_cases import session_interrupt_operations, session_interrupt_cursors
from session_kill_cases import session_kill_commands, session_kill_cursors
from session_listing_cases import session_listing_cases


def node_all(addresses, client):
    return len(shared_node_drivers(addresses))


def node_discovery(addresses, client):
    return node_driver(addresses, "connection_diagnostic_driver.mjs")


def node_tailable(addresses, client):
    return node_driver(addresses, "tailable_driver.mjs")


def node_record_ids(addresses, client):
    return node_driver(addresses, "record_ids_driver.mjs")


def node_clustered(addresses, client):
    return node_driver(addresses, "clustered_driver.mjs")


def node_explain_reads(addresses, client):
    return node_driver(addresses, "explain_reads_driver.mjs")


def node_explain_writes(addresses, client):
    return node_driver(addresses, "explain_writes_driver.mjs")


def node_explain_aggregate(addresses, client):
    return node_driver(addresses, "explain_aggregate_driver.mjs")


def node_read_collation(addresses, client):
    return node_driver(addresses, "read_collation_driver.mjs")


def node_views(addresses, client):
    return node_driver(addresses, "view_driver.mjs")


def node_javascript(addresses, client):
    return node_driver(addresses, "javascript_driver.mjs")


def node_geo(addresses, client):
    return node_driver(addresses, "geo_driver.mjs")


def node_timeseries(addresses, client):
    return node_driver(addresses, "timeseries_driver.mjs")


def node_collection_stats(addresses, client):
    return node_driver(addresses, "collection_stats_driver.mjs")


def node_text(addresses, client):
    return node_driver(addresses, "text_driver.mjs")


def node_reindex(addresses, client):
    return node_driver(addresses, "reindex_driver.mjs")


def node_maintenance(addresses, client):
    return node_driver(addresses, "maintenance_driver.mjs")


def node_write_reply(addresses, client):
    return node_driver(addresses, "write_reply_driver.mjs")


SUITES = {suite.__name__: suite for suite in (
    connection_diagnostics,
    aggregate_sort_cases, bucket_auto_cases, bucket_stage_cases, coll_stats_stage_cases,
    collection_stats, database_hash_cases, data_size, documents_source_cases,
    collection_stats_lifecycle, collection_stats_phases, database_stats,
    count_builtin_clocks, count_builtin_plans,
    distinct_paths, distinct_validation, distinct_response_limits,
    database_stats_lifecycle, database_stats_phases,
    explain_envelopes, explain_find, explain_wire, explain_nested_find,
    explain_sort, explain_sort_options, explain_sort_paths, explain_sort_bounds,
    explain_point_forms, explain_point_values, explain_index_points,
    explain_identifier_ranges, explain_identifier_values, index_secondary_explain,
    index_multikey_explain, index_secondary_explain_error,
    densify_cases, densify_resources,
    validate_metadata_cases,
    validate_cases,
    catalog_stage_cases,
    index_stats_cases,
    index_hashed_definition,
    plan_cache_stats_cases,
    plan_cache_session_metadata,
    index_partial_plan_cache,
    plan_cache_filters_cases,
    query_sources_cases,
    query_controls_cases,
    deployment_stages_cases,
    search_indexes_cases,
    geo_predicates_cases,
    geo_indexes_cases,
    near_find_cases,
    geo_near_cases,
    near_commands_cases,
    near_options_cases,
    text_indexes_cases,
    text_catalog_cases,
    text_query_cases,
    text_languages_cases,
    text_options_cases,
    text_aggregate_cases,
    text_commands_cases,
    text_explain_cases,
    replica_commands_cases,
    router_commands_cases,
    deployment_wire_cases,
    sharding_commands_cases,
    commit_quorum_cases,
    reindex_cases,
    compaction_cases,
    backup_commands_cases,
    server_admin_cases,
    server_status_cases,
    split_vector_cases,
    gated_commands_cases,
    dbcheck_cases,
    dbcheck_scans,
    cluster_parameters_cases,
    feature_commands_cases,
    capped_collections_cases,
    capped_conversion_cases,
    profiler_cases,
    role_commands_cases,
    user_commands_cases,
    authentication_cases,
    apply_ops_cases,
    javascript_cases,
    js_accumulator_cases,
    map_reduce_cases,
    tailable_cases,
    wildcard_indexes_cases,
    wildcard_reads_cases,
    return_keys_cases,
    find_sort_ties_cases,
    record_ids_cases,
    competing_sorts_cases,
    find_metadata_cases,
    aggregate_metadata_cases,
    collation_options_cases,
    collation_reads_cases,
    collation_commands_cases,
    collation_raw_cases,
    collation_writes_cases,
    collation_indexes_cases,
    collation_index_reads_cases,
    collation_index_keys_cases,
    collation_collections_cases,
    collation_defaults_cases,
    collation_identifiers_cases,
    insert_reservations_cases,
    identifier_options_cases,
    collation_views_cases,
    collation_view_reads_cases,
    collation_joins_cases,
    membership_hints_cases,
    collation_map_reduce_cases,
    collation_outputs_cases,
    collation_plan_cache_cases,
    clustered_collections_cases,
    clustered_indexes_cases,
    storage_catalog_cases,
    clustered_reads_cases,
    clustered_record_ids_cases,
    clustered_conversion_cases,
    clustered_writes_cases,
    clustered_tailable_cases,
    clustered_explain_cases,
    clustered_bounds_cases,
    clustered_metrics_cases,
    explain_count_cases,
    explain_distinct_cases,
    explain_trials_cases,
    explain_writes_cases,
    explain_write_sorts_cases,
    write_selection_cases,
    explain_write_options_cases,
    explain_aggregate_cases,
    explain_aggregate_sorts_cases,
    explain_aggregate_stages_cases,
    explain_aggregate_options_cases,
    explain_documents_cases,
    explain_sources_cases,
    explain_views_cases,
    explain_aggregate_pairs_cases,
    explain_point_collations_cases,
    explain_group_stages_cases,
    explain_groups_cases,
    explain_group_distinct_cases,
    group_distinct_cases,
    explain_view_reads_cases,
    distinct_path_expression_cases,
    explain_group_trials_cases,
    explain_map_reduce_cases,
    explain_point_projections_cases,
    explain_clustered_trials_cases,
    explain_collation_bounds_cases,
    explain_find_scans_cases,
    explain_find_natural_cases,
    explain_find_trials_cases,
    explain_find_sorts_cases,
    explain_count_collations_cases,
    explain_facets_cases,
    explain_graph_lookup_cases,
    explain_union_cases,
    join_pages_cases,
    explain_lookup_cases,
    explain_expression_indexes_cases,
    explain_native_lookup_cases,
    lookup_join_results_cases,
    explain_bucket_stages_cases,
    explain_redact_filters_cases,
    explain_densify_cases,
    explain_index_predicates_cases,
    explain_windows_cases,
    explain_fill_cases,
    window_demand_cases,
    explain_cursor_batches_cases,
    explain_aggregate_text_cases,
    explain_text_or_cases,
    explain_proximity_cases,
    explain_search_commands_cases,
    explain_geo_indexes_cases,
    geo_index_results_cases,
    timeseries_catalog_cases,
    timeseries_changes_cases,
    timeseries_diagnostics_cases,
    timeseries_unpack_cases,
    timeseries_measurements_cases,
    timeseries_reads_cases,
    timeseries_indexes_cases,
    timeseries_index_changes_cases,
    timeseries_partial_indexes_cases,
    timeseries_updates_cases,
    timeseries_deletes_cases,
    timeseries_bulk_cases,
    timeseries_geo_indexes_cases,
    timeseries_geo_near_cases,
    timeseries_geo_reads_cases,
    timeseries_counts_cases,
    timeseries_stats_cases,
    collection_counters_cases,
    timeseries_output_cases,
    explain_timeseries_cases,
    timeseries_interop_cases,
    timeseries_index_builds_cases,
    text_or_results_cases,
    hint_diagnostics,
    hint_diagnostic_normalization,
    hint_diagnostic_values,
    hint_diagnostic_options,
    hint_diagnostic_catalog,
    tailable_runtime,
    exhaust_cases,
    node_tailable,
    node_record_ids,
    node_clustered,
    node_explain_reads,
    node_explain_writes,
    node_explain_aggregate,
    read_collation_parser,
    read_collation_phases,
    read_collation_binary,
    node_read_collation,
    node_views, view_creations, view_cursors, view_catalog, view_reads, view_phases,
    view_queries, view_scopes, view_builtin_plans,
    natural_cases, view_find_options, read_deadline_validation, read_deadline_continuations,
    server_lifecycle,
    read_concern_validation, read_concern_phases, read_concern_raw, read_concern_wire,
    read_concern_operations, read_concern_cursors, shared_write_concerns, shared_write_concern_phases,
    shared_concern_order, concern_provenance, ddl_write_concerns, ddl_concern_phases,
    plan_cache_clear_cases, plan_cache_clear_raw_cases, plan_cache_clear_lifetime_cases,
    plan_cache_namespace_cases, plan_cache_deadline_validation, plan_cache_generic_metadata,
    plan_cache_duplicate_fields,
    count_queries, count_parser, count_depth, count_trials, count_uuid_and_driver,
    count_trial_errors, count_exact_depth, count_identifier_depth, automatic_sparse_api_counts,
    distinct_commands, distinct_indexes, distinct_numeric_updates, distinct_query_plans,
    find_modify_commands, find_modify_phases,
    update_cases, array_update_cases, positional_cases,
    find_modify_selection, find_modify_diagnostics, find_modify_field_order,
    update_command_let, binding_error_contexts, bulk_write_commands, bulk_write_phases,
    statement_hints, statement_options, statement_scans, write_envelopes, write_envelope_phases,
    write_acknowledgment, write_controls, timestamp_write_cases, pipeline_update_cases,
    collection_validator_writes, index_unique_writes, index_partial_writes,
    facet_stage_cases, filemd5_cases, fill_cases, graph_lookup, gridfs_cases, list_commands_envelopes,
    list_commands_wire, node_all, node_discovery, node_geo, node_text, node_reindex, node_maintenance, node_write_reply,
    node_javascript, node_timeseries, node_collection_stats,
    index_merge_explain, lookup_envelopes, lookup_pipelines, metadata_cases, redact_cases,
    merge_cases, moving_average_cases, out_cases, sample_cases, server_parameters, startup_options, union_with,
    kill_all_sessions, session_interrupt_operations, session_interrupt_cursors,
    session_kill_commands, session_kill_cursors, session_listing_cases, shift_cases, window_cases,
    window_selection_cases, expression_n_bounds, expression_n_parser, expression_n_values,
    group_n_initializers, group_n_parser, group_n_values,
    range_window_cases, date_arithmetic_values, date_arithmetic_calendars,
    window_statistics_cases, group_quantile_parser, group_quantile_values,
    window_covariance_cases, window_calculus_cases,
    window_ranked_cases, sort_ties_cases, group_ranked_parser, group_ranked_order, group_ranked_errors,
    group_ranked_array_keys, group_ranked_key_paths,
    conversion_types_cases, conversion_errors_cases, expression_cast_fixtures, expression_cast_parser,
    expression_cast_optimization, expression_cast_scopes, expression_cast_updates,
    expression_cast_resources, expression_cast_input_resources, expression_cast_cursor_resources,
    expression_quantile_parser, expression_quantile_values,
)}

SUITES.update(independent_suites())


# Partition only suites whose independent setups can be run in any order.
PARTS = {**PARTITIONS, "explain_aggregate_sorts_cases": 4, "explain_find_sorts_cases": 4}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("suites", choices=sorted(SUITES), nargs="+")
    args = parser.parse_args()
    if not Path("/.dockerenv").exists() and not Path("/run/.containerenv").exists():
        raise RuntimeError("live comparisons require a container")
    try:
        jobs = worker_count("MAKO_MONGODB_COMPARE_JOBS")
    except ValueError as error:
        parser.error(str(error))
    results = Path(os.environ["CARGO_TARGET_DIR"]) / "mongodb-compare"
    results.mkdir(exist_ok=True)
    record = results / "result.json"
    record.unlink(missing_ok=True)
    selected = {name: SUITES[name] for name in args.suites}
    version, digest, counts = compare(selected, results, jobs, PARTS)
    result = {"reference_version": version, "binary_sha256": digest, "checks": counts}
    record.write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result), flush=True)


if __name__ == "__main__":
    main()
