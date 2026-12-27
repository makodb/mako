"""Assemble and audit the source-only specification before loading any adapter."""

import ast
from collections import Counter
from contextlib import contextmanager
from copy import deepcopy
from dataclasses import fields, is_dataclass, replace
from functools import cache, lru_cache
import gc
import hashlib
import json
from pathlib import Path
import re
import sys

import sources
import crud_declarations
import crud_prose
import stream_prose
import session_prose
import transaction_prose
import retry_prose
import adaptive_prose
import driver_scope
import driver_review
import unified

sys.path.insert(0, str(sources.SPEC))

from mongo80.histories import histories, storage_histories
from mongo80 import bit_cases, date_cases, placement_cases, projection_cases, range_cases, routing
from mongo80 import client_errors, client_lifetime, database_api, refinement
from mongo80 import dedicated, dedicated_auto, dedicated_load, dedicated_ranges, dedicated_writes
from mongo80 import drain_last, jumbo, metadata_indexes, redistribution
from mongo80 import commit_counts, pin_statements, pinning, routed_txn, routing_admin
from mongo80 import transaction_backoff, transaction_timeout
from mongo80 import transaction_defaults, transaction_selection, distinct_priming
from mongo80 import transaction_rejections
from mongo80 import schema_cases
from mongo80 import fulltext_cases
from mongo80 import map_reduce
from mongo80 import fail_points, scripting_cases, server_discovery, server_faults, server_routers
from mongo80 import stream_split
from mongo80 import query_stats, query_grants
from mongo80 import calendar_grids, compound_unique, covered_paths, distinct_cases, element_cases
from mongo80 import operator_clients, operator_trials
from mongo80 import maintenance
from mongo80 import index_quorum
from mongo80 import live_quorum
from mongo80 import concern_catalog, concern_errors, concern_files, gridfs, grid_retries
from mongo80 import driver_helpers
from mongo80 import handshake_env
from mongo80 import overload, overload_txn, retry_batches, retry_client_bulk, retry_writes
from mongo80 import grid_abort, grid_catalog, grid_numbers
from mongo80 import grid_clock
from mongo80 import grid_client, grid_copy, grid_edits, grid_files, grid_ids, grid_partial, grid_removal, grid_streams
from mongo80 import grid_rejection
from mongo80 import runner_grid
from mongo80 import node_admin
from mongo80 import audit, certificates, lifecycle, measurements, retention, rotation, series_changes, series_routing
from mongo80 import voters
from mongo80 import geo_near_cases
from mongo80 import geo_arc_cases, geo_cases
from mongo80 import search_indexes
from mongo80 import cluster_catalog, clustered, wildcards
from mongo80 import collection_move, cursor_outage, interval_moves, outage, owners, partition_batches, partition_growth, partitions
from mongo80 import shard_statistics, shard_transactions, transfer_handoff, transfer_loss, transfer_restart
from mongo80 import collection_api
from mongo80 import partition_atomic, partition_distribution, partition_moves, partition_reduce
from mongo80 import partition_admission, partition_cleanup, partition_drain, partition_indexes, partition_pause
from mongo80 import index_cleanup, index_outage, index_removal, owner_indexes
from mongo80 import cursor_outage_client
from mongo80 import exhaust
from mongo80 import boundaries, client_batches, client_exhaust
from mongo80 import descriptions, client_settings, client_owners, client_modify, client_txn_opts
from mongo80 import callback_client, client_commit, estimated, stored_keys, update_programs
from mongo80 import api_peer, api_programs, api_uri, crud_programs, preferred_output, silent_hints, write_responses
from mongo80 import crud_bulk, crud_pairs, crud_surface, crud_writes
from mongo80 import apm, client_metadata, monitored_concern, monitored_reads, monitored_writes, private_events
from mongo80 import command_logs, discovery_callbacks, discovery_logs, monitored_batches, private_logs, selection_logs
from mongo80 import log_limits
from mongo80 import heartbeat_modes, heartbeat_outage, ordinary_connection, selection_outage, topology_events, topology_logs
from mongo80 import monitor_recovery, pool_events, pool_faults, primary_change, runner_callbacks, runner_cases, runner_retries
from mongo80 import pool_settings, socket_timeouts, topology_snapshots
from mongo80 import runner_crud, runner_sensitive, runner_sessions, runner_transactions, runner_watches
from mongo80 import implicit_reads, retry_errors
from mongo80 import retry_clocks
from mongo80 import session_isolation
from mongo80 import idle_connection
from mongo80 import stream_fallback
from mongo80 import retry_selection
from mongo80 import runner_bounds
from mongo80 import monitor_progress
from mongo80 import background_auth
from mongo80 import commit_programs, transaction_catalog, transaction_commit_loss, transaction_faults, transaction_writes
from mongo80 import legacy_hello
from mongo80 import bson_time, client_compression, driver_runtime, library, socket_calls, tls_streams
from mongo80 import message_inputs, message_sections
from mongo80 import compression_ping
from mongo80 import uri_parser, uri_settings, wire_compression
from mongo80 import uri_constraints, uri_literals
from mongo80 import uri_mechanisms
from mongo80 import uri_controls, uri_disclosure, uri_prose, uri_release
from mongo80 import uri_typed
from mongo80 import dns_srv, dns_txt, public_suffix
from mongo80 import dns_poll, dns_public, dns_seeds
from mongo80 import log_settings
from mongo80 import status_options
from mongo80 import identity_options
from mongo80 import collection_management, index_conversion
from mongo80 import restricted_admin
from mongo80 import boolean_arguments, declared_any, forwarded_options, time_ceiling
from mongo80 import session_context
from mongo80 import search_option_pairs, search_service
from mongo80 import query_telemetry
from mongo80 import index_forms
from mongo80 import snapshot_cursors
from mongo80 import analysis_orphans, analysis_workload
from mongo80 import database_sizes
from mongo80 import shared_arguments
from mongo80 import participant_lookup, participant_options, shard_admission, shard_quantiles, shard_samples
from mongo80 import placement_versions
from mongo80 import split_aggregates
from mongo80 import bucket_rewrites
from mongo80 import supplied
from mongo80 import version_phases
from mongo80 import shard_streams
from mongo80 import external_pipes
from mongo80 import resharding_fields
from mongo80 import declared_placement, shard_fields
from mongo80 import command_aliases
from mongo80 import applier_tasks
from mongo80 import migration_fields
from mongo80 import retry_receipts
from mongo80 import prepared
from mongo80 import child_sessions, declared_transactions
from mongo80 import exchange
from mongo80 import cursor_metrics
from mongo80 import index_replies
from mongo80 import arithmetic_plans, calendar_input, epoch_controls, objectid_seconds, renard_cases, scale_controls
from mongo80 import bucket_chains
from mongo80 import find_computed, find_remainders, remainder_cases
from mongo80 import computed_images
from mongo80 import find_expressions
from mongo80 import image_expressions
from mongo80 import pipeline_expressions
from mongo80 import selector_expressions
from mongo80 import array_images
from mongo80 import text_images
from mongo80 import index_metadata
from mongo80 import image_collation
from mongo80 import array_collation
from mongo80 import find_constraints
from mongo80 import date_readings
from mongo80 import pipeline_constraints
from mongo80 import date_directives, round_boundaries, zone_arguments, zone_precedence
from mongo80 import request_metadata
from mongo80 import preference_tags
from mongo80 import hello_fields
from mongo80 import legacy_fields
from mongo80 import scan_resume
from mongo80 import empty_timestamps
from mongo80 import role_resources
from mongo80 import storage_statistics
from mongo80 import catalog_declarations
from mongo80 import catalog_storage, declared_storage
from mongo80 import encrypted_crud
from mongo80 import encrypted_catalog
from mongo80 import auth_monitor, auth_retries, balanced, balanced_logs, key_vault, lb_programs, primary_catchup
from mongo80 import balanced_disconnect
from mongo80 import crypt_commands, oidc, queryable
from mongo80 import record_replication
from mongo80 import await_commit, initial_sync, member_discovery, member_scan, replica_options
from mongo80 import forced_stepdown, partition_source, reshard_recovery, retry_timeouts, sync_chaining
from mongo80 import secondary_reconfiguration
from mongo80 import ddl_backup, required_api
from mongo80 import index_progress, isolation_client
from mongo80 import admission, concern_options, concern_rejections, operational_options, oplog_replay
from mongo80 import named_concerns, routed_concerns, routed_isolation
from mongo80 import collection_guards
from mongo80 import analysis_command, shard_analysis
from mongo80 import address_rules
from mongo80 import internal_info
from mongo80 import certificate_users
from mongo80 import logout
from mongo80 import encrypted_metadata
from mongo80 import router_options
from mongo80 import inspection
from mongo80 import renames
from mongo80 import engine_options
from mongo80 import query_analyzer
from mongo80 import observed_queries
from mongo80 import sample_markers
from mongo80 import binary_cases, calendar_cases, conversion_cases, date_form_cases, date_input_cases, date_math_cases
from mongo80 import bson_cases, numeric_order_cases, path_cases, project_cases, sort_cases
from mongo80 import comparison_cases, filtered_cases, multikey_joins, selector_cases, write_path_cases
from mongo80 import decimal_cases, gap_cases, graph_cases, pattern_cases, quantile_cases, quantile_ranks
from mongo80 import decimal_inputs
from mongo80 import reduction_cases, series_cases, text_cases, text_transform_cases
from mongo80 import hashed_cases
from mongo80 import fusion_cases
from mongo80 import angle_cases
from mongo80 import sample_plans, sample_views, sampling_cases
from mongo80 import redaction_cases
from mongo80.client import ComparedCall, PublishedCall, histories as client_histories
from mongo80.catalog_cases import histories as catalog_histories
from mongo80.bulk import histories as bulk_histories
from mongo80.bulk_client import histories as bulk_client_histories
from mongo80.aggregate_cases import histories as aggregate_histories
from mongo80.atomic_client import histories as atomic_client_histories
from mongo80 import api_continuations, api_exclusions, api_primary, read_admission, result_cases
from mongo80 import api_catalog_fields, api_cursor_fields, api_encrypted_fields, api_read_fields, api_write_fields
from mongo80 import api_count_controls, api_cursor_controls, api_stable_catalog, api_stable_reads, api_stable_writes
from mongo80 import api_stable_indexes
from mongo80 import api_stable_storage
from mongo80 import api_stable_cursor
from mongo80 import api_stable_stream
from mongo80 import api_stable_hello
from mongo80 import api_stable_exchange
from mongo80 import api_stable_session
from mongo80 import api_stable_txn
from mongo80 import api_stable_restrictions
from mongo80 import api_stable_shared
from mongo80 import monitored_admin, monitored_interrupt, monitored_replica, monitored_router
from mongo80 import applied_defaults, default_admission, default_propagation
from mongo80.stable import histories as stable_histories
from mongo80 import capped_option_pairs, catalog_option_pairs, diagnostic_option_pairs
from mongo80 import diagnostic_values
from mongo80 import operation_access
from mongo80 import identity_option_pairs, index_option_pairs, map_option_pairs, option_pairs
from mongo80 import declared_find_documents
from mongo80 import declared_boolean_writes, declared_routing_booleans
from mongo80 import declared_administration, declared_booleans, declared_queries, declared_writes
from mongo80 import candidate_keys, catalog_names, cursor_collection, role_graph, role_members
from mongo80 import schema_limits, schema_types
from mongo80 import declared_hello, declared_metadata
from mongo80 import declared_privileges, declared_sessions
from mongo80 import declared_catalog, declared_changes, declared_encryption, declared_identity
from mongo80 import collated_indexes, collation_catalog, collation_runs, linguistic_cases
from mongo80 import bson_option_values, dynamic_option_pairs
from mongo80 import account_option_pairs, rotation_option_pairs, sampling_option_pairs
from mongo80 import rotation_bson
from mongo80 import admin_option_pairs, operation_option_pairs, registration_option_pairs
from mongo80 import move_option_pairs, range_option_pairs, route_option_pairs, shape_option_pairs
from mongo80 import recipient_option_pairs, write_boundaries, write_option_pairs
from mongo80 import capped, configured, database_hash, diagnostics, explain, logging, metadata, profiling, range_size
from mongo80 import backup_barriers, command_directory
from mongo80 import bson_vectors
from mongo80 import vector_views
from mongo80 import bson_prose
from mongo80 import bson_corpus
from mongo80 import corpus_storage
from mongo80 import vector_helpers
from mongo80 import handshake_helpers
from mongo80 import metadata_updates
from mongo80 import plain_validation
from mongo80 import selection_prose
from mongo80 import heartbeat_prose, monitor_scenarios
from mongo80 import timeout_prose
from mongo80 import timeout_transactions
from mongo80 import timeout_gridfs
from mongo80 import timeout_streams
from mongo80 import timeout_tailable
from mongo80 import timeout_vault
from mongo80 import oidc_human
from mongo80 import trace_cursors, trace_errors, trace_fields, trace_prose
from mongo80 import generic_commands
from mongo80 import dbrefs
from mongo80 import uuid_binary
from mongo80 import pool_queue
from mongo80 import pool_lifetime
from mongo80 import logical_end
from mongo80 import monitor_deadlines
from mongo80 import socket_deadlines
from mongo80 import search_helpers
from mongo80 import pool_logging
from mongo80 import cmap_scripts
from mongo80 import srv_validators
from mongo80 import srv_rescans
from mongo80 import retry_origin
from mongo80 import selection_waiters
from mongo80 import establishment_limits
from mongo80 import scan_cooldown
from mongo80 import foreground_checks
from mongo80 import overload_options
from mongo80 import prewrite_labels
from mongo80 import service_certificates
from mongo80 import reply_sections
from mongo80 import pool_preparation
from mongo80 import session_identities
from mongo80 import ocsp_paths
from mongo80 import ocsp_staples
from mongo80 import scram_reconnect
from mongo80 import oidc_files
from mongo80 import oidc_providers
from mongo80 import aws_conversation
from mongo80 import aws_refresh
from mongo80 import sfp_connectivity
from mongo80 import budget_options, budget_sessions, catalog_deadlines, read_deadlines, retry_budget
from mongo80 import catalog_enumeration, enumerate_collections, ocsp_prose, scram_prose, secondary_seeds
from mongo80 import description_times, server_choice
from mongo80 import discovery_phases
from mongo80 import discovery_roles
from mongo80 import lag_prose
from mongo80 import socks_prose
from mongo80 import timeout_auth
from mongo80 import handshake_mechanisms
from mongo80 import cursor_client, find_cases, settings, statistics, tail, tail_client, usage
from mongo80 import limit_cases, setter_mapping
from mongo80 import bulk_cleanup
from mongo80 import bulk as bulk_model, bulk_client, bulk_failures, bulk_handles, collection_bulk
from mongo80 import bulk_counts, bulk_duplicates, bulk_faults, bulk_oversize, bulk_pages, bulk_sizes
from mongo80 import bulk_namespace, bulk_payload, bulk_silent
from mongo80 import adaptive_retries, retry_members, retry_pool, retry_sequences, router_retries
from mongo80 import server_retry_clocks
from mongo80 import generated_ids, insert_details, stream_recovery, stream_router_faults
from mongo80 import collection_validation
from mongo80 import name_calls, name_validation, namespace_errors
from mongo80 import bulk_split_errors, bulk_upserts, null_upserts
from mongo80 import collated_projections, collated_sets, collation_cases, merge_cases, output, output_client
from mongo80 import catalog_client, catalog_options, crud_cases, facet_cases, index_cases as index_conditions
from mongo80 import index_controls
from mongo80 import array_cases, bucket_cases, join_cases, numeric_cases, object_cases, view_cases, window_cases
from mongo80 import builtin_roles, cursor_roles, qualified_roles, router_cache
from mongo80 import defaults, interrupt, locks, plan_cache, query_settings, role_cases, secure, topology, user_cases
from mongo80 import causal, causal_client, causal_programs, snapshot, snapshot_client, stable_client
from mongo80 import snapshot_errors, snapshot_programs
from mongo80 import stream_catalog, stream_client, streams, watch_failures, watch_programs, watch_scope
from mongo80 import cross_rename, routed_restart, stream_restart, stream_sharding
from mongo80 import stream_expired, stream_members, stream_routed
from mongo80 import stream_initial, stream_positions, watch_catalog, watch_changes, watch_resume
from mongo80 import stream_deferred
from mongo80 import stream_comments
from mongo80 import aggregate_stream
from mongo80 import stream_expanded, stream_image_client, stream_images, stream_transaction
from mongo80 import session_atomic, session_catalog, session_commands, session_methods, session_namespaces
from mongo80 import session_bulk, session_checkout, session_gridfs, session_watch
from mongo80 import session_retire
from mongo80 import session_sweep
from mongo80 import session_support
from mongo80 import session_buffer, session_fork, session_gossip, session_heartbeat, session_preference, session_reuse
from mongo80 import concern_helpers, concerns, replica, retry, retry_client, session_access, session_client, sessions
from mongo80 import session_store
from mongo80 import cluster_parameters, expiry, oplog, read_limits, transaction_client, transactions, write_block
from mongo80 import timeout_counters
from mongo80.terms import Bind, CatalogPage, Contains, Elements, FreshPassword, IfPresent, Kind, Number, OneOf, Ref
from mongo80.terms import RecoveryResult, SamplePage
from mongo80.terms import InterruptCommit, Long, ProcessExit
import ledger
import matrix
import operator_usage


VOTER_CONTROLS = (primary_catchup, record_replication, member_discovery, initial_sync, reshard_recovery,
                  ddl_backup,
                  retry_timeouts, sync_chaining, await_commit, partition_source, routed_isolation)
PRIVATE_SUITES = (*(m.SUITE for m in VOTER_CONTROLS), resharding_fields.CONTROL,
                  balanced.SUITE, balanced_logs.SUITE, key_vault.SUITE, oidc.SUITE, queryable.SUITE,
                  required_api.SUITE)
STRICT_FIELDS = (api_read_fields, api_write_fields, api_catalog_fields, api_encrypted_fields, api_cursor_fields)
API_OPTIONS = (*STRICT_FIELDS, api_cursor_controls, api_count_controls, api_stable_reads, api_stable_writes,
               api_stable_catalog,
               api_stable_indexes, api_stable_storage, api_stable_cursor, api_stable_stream, api_stable_hello,
               api_stable_exchange, api_stable_session, api_stable_txn, api_stable_restrictions, api_stable_shared)

OPTION_TYPES = {"read_type_": option_pairs, "write_type_": write_option_pairs,
                "write_boundary_": write_boundaries, "index_type_": index_option_pairs,
                "catalog_type_": catalog_option_pairs, "identity_type_": identity_option_pairs,
                "shape_type_": shape_option_pairs, "capped_type_": capped_option_pairs,
                "diagnostic_type_": diagnostic_option_pairs, "map_type_": map_option_pairs,
                diagnostic_values.PREFIX: diagnostic_values,
                "route_type_": route_option_pairs, "range_type_": range_option_pairs,
                "move_type_": move_option_pairs, "recipient_type_": recipient_option_pairs,
                "registration_type_": registration_option_pairs, search_option_pairs.PREFIX: search_option_pairs,
                admin_option_pairs.PREFIX: admin_option_pairs, operation_option_pairs.PREFIX: operation_option_pairs,
                sampling_option_pairs.PREFIX: sampling_option_pairs, account_option_pairs.PREFIX: account_option_pairs,
                rotation_option_pairs.PREFIX: rotation_option_pairs, dynamic_option_pairs.PREFIX: dynamic_option_pairs,
                bson_option_values.PREFIX: bson_option_values,
                declared_any.PREFIX: declared_any,
                boolean_arguments.PREFIX: boolean_arguments,
                time_ceiling.PREFIX: time_ceiling,
                declared_catalog.PREFIX: declared_catalog,
                declared_changes.PREFIX: declared_changes,
                declared_identity.PREFIX: declared_identity,
                declared_encryption.PREFIX: declared_encryption,
                declared_privileges.PREFIX: declared_privileges,
                declared_sessions.PREFIX: declared_sessions,
                declared_hello.PREFIX: declared_hello,
                declared_metadata.PREFIX: declared_metadata,
                declared_writes.PREFIX: declared_writes,
                declared_administration.PREFIX: declared_administration,
                declared_queries.PREFIX: declared_queries,
                cursor_collection.PREFIX: cursor_collection,
                role_members.PREFIX: role_members,
                role_graph.PREFIX: role_graph,
                schema_types.PREFIX: schema_types,
                schema_limits.PREFIX: schema_limits,
                catalog_names.PREFIX: catalog_names,
                candidate_keys.PREFIX: candidate_keys,
                declared_booleans.PREFIX: declared_booleans,
                declared_boolean_writes.PREFIX: declared_boolean_writes,
                declared_routing_booleans.PREFIX: declared_routing_booleans,
                declared_find_documents.PREFIX: declared_find_documents}
OBSERVER_SUITES = (auth_retries.SUITE, auth_monitor.SUITE, lb_programs.SUITE)


# Each family contributes to the raw aggregate suite, the monitored
# client suite and a focused suite containing both sets of histories.
AGGREGATE_FAMILIES = {
    "renard-tables": renard_cases,
    "bucket-chains": bucket_chains,
    "bucket-scales": scale_controls,
    "hashed-keys": hashed_cases,
    "fusion": fusion_cases,
    "angles": angle_cases,
    "sampling": sampling_cases,
    "sample-views": sample_views,
    "redaction": redaction_cases,
    "object-expressions": object_cases,
    "numeric": numeric_cases,
    "numeric-order": numeric_order_cases,
    "field-paths": path_cases,
    "array-updates": filtered_cases,
    "array-sort": sort_cases,
    "compound-comparisons": comparison_cases,
    "expression-selectors": selector_cases,
    "multikey-joins": multikey_joins,
    "spherical-geometry": geo_arc_cases,
    "project-paths": project_cases,
    "graph": graph_cases,
    "quantiles": quantile_cases,
    "quantile-ranks": quantile_ranks,
    "gaps": gap_cases,
    "series": series_cases,
    "reductions": reduction_cases,
    "date-math": date_math_cases,
    "epoch-parts": epoch_controls,
    "arithmetic-plans": arithmetic_plans,
    "remainder-expressions": remainder_cases,
    "find-remainders": find_remainders,
    "find-computed": find_computed,
    "computed-images": computed_images,
    "find-expressions": find_expressions,
    "image-expressions": image_expressions,
    "pipeline-expressions": pipeline_expressions,
    "selector-expressions": selector_expressions,
    "array-images": array_images,
    "text-images": text_images,
    "index-metadata": index_metadata,
    "image-collation": image_collation,
    "array-collation": array_collation,
    "calendar-input": calendar_input,
    "zone-arguments": zone_arguments,
    "zone-precedence": zone_precedence,
    "round-boundaries": round_boundaries,
    "date-directives": date_directives,
    "objectid-seconds": objectid_seconds,
    "date-forms": date_form_cases,
    "date-input": date_input_cases,
    "calendar": calendar_cases,
    "binary": binary_cases,
    "bson-values": bson_cases,
    "conversions": conversion_cases,
    "patterns": pattern_cases,
    "strings": text_transform_cases,
    "text-units": text_cases,
}


def contract_id():
    return contract_id_with_manifest(None)


def contract_id_with_manifest(candidate):
    """Preview a generated manifest without replacing the reviewed file."""
    sha = hashlib.sha256()
    files = [*sources.SPEC.glob("*.json"), *sources.SPEC.glob("*.sha256"),
             *sources.SPEC.glob("mongo80/*.py"), *sources.SPEC.glob("v1/*.json")]
    history = sources.SPEC / "histories.sha256"
    if candidate is not None and history not in files:
        files.append(history)
    for path in sorted(files):
        sha.update(path.relative_to(sources.SPEC).as_posix().encode() + b"\0")
        data = candidate if path == history and candidate is not None else path.read_bytes()
        sha.update(data + b"\0")
    return sha.hexdigest()


def harness_id(home=sources.HOME):
    """Identify the runner, scheduler, adapters and offline tests separately."""
    sha = hashlib.sha256()
    root = home.parents[2]
    files = [p for p in home.iterdir() if p.suffix in (".py", ".h", ".c", ".cjs", ".java") and p.is_file()]
    files.extend((home / "rust-observer").glob("Cargo.*"))
    files.extend(home.glob("dns-resolv.conf"))
    files.extend((home / "rust-observer/src").rglob("*.rs"))
    files.extend([home / "rust_units.txt", home.parent / "reference.json", root / "scripts/mongodb_in_container.sh",
                  root / "scripts/test_mongodb.sh"])
    for path in sorted(files):
        sha.update(path.relative_to(root).as_posix().encode() + b"\0")
        sha.update(hashlib.sha256(path.read_bytes()).digest())
    return sha.hexdigest()


@contextmanager
def defer_cycle_scans():
    """Build or serialize the bounded plan trees before the next cyclic GC scan."""
    enabled = gc.isenabled()
    if enabled:
        gc.disable()
    try:
        yield
    finally:
        if enabled:
            gc.enable()


_HANDLE_LITERALS = frozenset((type(None), str, int, bool, float, bytes, Long, Kind))


@cache
def _field_names(cls):
    """Only the declared dataclass shape is shared. Always visit the current values."""
    return tuple(field.name for field in fields(cls))


def handles(pattern, *, allow_agreement=False):
    # Literal data make up most nodes in a history. Preserve the full
    # validation below for every symbolic term, including subclasses.
    kind = type(pattern)
    if kind in _HANDLE_LITERALS:
        return
    if kind is dict or isinstance(pattern, (list, tuple)):
        for child in (pattern.values() if kind is dict else pattern):
            if type(child) not in _HANDLE_LITERALS:
                yield from handles(child)
    elif isinstance(pattern, SamplePage):
        if list(handles(pattern.members.population)):
            raise ValueError("sample page entries must be ground")
    elif isinstance(pattern, CatalogPage):
        if list(handles(pattern.members)):
            raise ValueError("catalog page entries must be ground")
    elif isinstance(pattern, Elements):
        terms = list(handles((pattern.member, pattern.first)))
        if type(pattern.minimum) is not int or pattern.minimum < 0 or any(type(t) is Bind for t in terms):
            raise ValueError("invalid variable-length array")
        yield from terms
    elif isinstance(pattern, IfPresent):
        terms = list(handles(pattern.pattern))
        if any(type(term) is Bind for term in terms):
            raise ValueError("optional terms cannot introduce handles")
        yield from terms
    elif isinstance(pattern, RecoveryResult):
        if (type(pattern.token) is not Ref or pattern.token.kind is not Kind.DOCUMENT
                or pattern.nonempty.fields["events"] != pattern.empty.fields["events"]):
            raise ValueError("recovery choices require a delivered document and the same outgoing commands")
        yield pattern.token
        for branch in (pattern.nonempty, pattern.empty):
            local = {}
            for term in handles(branch):
                if type(term) is Bind:
                    if term.name in local or term.name == pattern.token.name:
                        raise ValueError("duplicate recovery binding")
                    local[term.name] = term.kind
                elif term.name not in local:
                    yield term
                elif term.kind is not None and local[term.name] != term.kind:
                    raise ValueError("incompatible recovery binding")
    elif isinstance(pattern, OneOf):
        if pattern.agreement is not None and not allow_agreement:
            raise ValueError("an agreement must be a top-level wire predicate")
        variants = [list(handles(choice)) for choice in pattern.choices]
        if len(variants) >= 2 and all(type(term) is Ref for row in variants for term in row):
            # Read-only branches may consult different earlier handles.
            # Validate every reference even when its branch is not taken.
            yield from dict.fromkeys(term for row in variants for term in row)
            return
        if len(variants) < 2 or any(row != variants[0] for row in variants[1:]):
            raise ValueError("alternatives require the same handle contract")
        yield from variants[0]
    elif isinstance(pattern, Bind):
        yield from handles(pattern.kind)
        yield pattern
    elif isinstance(pattern, Ref):
        yield pattern
    elif is_dataclass(pattern):
        for name in _field_names(kind):
            child = getattr(pattern, name)
            if type(child) not in _HANDLE_LITERALS:
                yield from handles(child)


def check_evidence(citation, files, docs=None, driver=None, limits=None):
    match = re.fullmatch(r"([\w./-]+)#L([1-9]\d*)(?:-L([1-9]\d*))?", citation)
    if not match or ".." in Path(match[1]).parts:
        raise ValueError(f"bad evidence location {citation}")
    path, start, end = match.groups()
    start, end = int(start), int(end or start)
    if end < start:
        raise ValueError(f"backward evidence range {citation}")
    if limits is not None:
        if path not in limits:
            raise ValueError(f"source bounds missing for {path}, regenerate the inventory")
        if end > limits[path]:
            raise ValueError(f"source lines missing {citation}")
    if (path in ("libmongoc/VERSION_CURRENT", "libmongoc/src/common/src/mlib/intencode.h",
                 "libmongoc/src/common/src/common-json.c")
            or path.startswith(("libmongoc/src/libmongoc/", "libmongoc/src/libbson/"))):
        if driver is None:
            return
        content = (driver / path.split("/", 1)[1]).read_text()
    elif path in files:
        if docs is None:
            return
        content = docs[path]
    else:
        raise ValueError(f"source is not locked {path}")
    lines = content.splitlines()
    if end > len(lines) or not any(s.strip() for s in lines[start - 1:end]):
        raise ValueError(f"source lines missing {citation}")


def validate_rules(data, commands, files, reviews, *, limits=None, docs=None, driver=None, serializers=()):
    for (name, _, _, _), (_, _, _, *lines) in reviews:
        for span in lines:
            check_evidence(f"manual/reference/command/{name}.txt#{span}", files, docs, driver, limits)
    names = {row["command"] for row in commands if row["removed"] is None}
    rules = {}
    for rule in json.loads(data):
        key = rule["id"]
        router = rule.get("witness") == server_routers.SUITE
        server = rule.get("witness") == server_faults.SUITE
        controls = (rule.get("witness") == fail_points.SUITE or router and key == server_routers.ISOLATION
                    or server and key in ("failpoint.commit", "failpoint.checkout"))
        native = (server or router or rule.get("witness") in
                  (server_discovery.SUITE, pool_faults.SUITE, *OBSERVER_SUITES)) and not controls
        admitted = names.union(fail_points.TEST_COMMANDS) if controls else names
        if key in (prepared.AUTHORITY, "wait.prepare"):
            if (rule["commands"] != [prepared.SETUP] or rule["layer"] != "server" or
                    "release/jstests/core/txns/libs/prepare_helpers.js#L12-L25" not in rule["evidence"]):
                raise ValueError("invalid prepareTransaction fixture authority")
            admitted = names | {prepared.SETUP}
        if native:
            admitted = names.union([fail_points.CONFIGURE])
        if key in ("client.vault_control", "client.vault_event_control", "client.balance_control"):
            if (rule["layer"] != "client" or rule["commands"] != [fail_points.CONFIGURE]
                    or not any(ref.startswith(sources.FAIL_COMMAND + "#") for ref in rule["evidence"])):
                raise ValueError("unregistered private test control")
            admitted = {fail_points.CONFIGURE}
        if (key in rules or not re.fullmatch(r"[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*", key)
                or rule["layer"] not in ("server", "wire", "client")
                or not rule["obligation"].strip() or not rule["evidence"]
                or set(rule["commands"]) - admitted):
            raise ValueError(f"invalid rule {key}")
        domains = {ref.split("/")[0] for ref in rule["evidence"]}
        required = {"server": "manual", "client": "libmongoc", "wire": "manual"}
        if "mandatoryReview" in rule and (rule.get("sourceReview") or not rule["mandatoryReview"].strip()):
            raise ValueError(f"inconsistent mandatory review for {key}")
        if controls:
            if (rule["layer"] != "server" or not key.startswith("failpoint.") or "sourceReview" in rule
                    or not any(c.startswith(sources.FAIL_COMMAND + "#") for c in rule["evidence"])):
                raise ValueError(f"invalid server test authority for {key}")
        elif native:
            if (rule["layer"] != "client" or not key.startswith("client.fault_") or "sourceReview" in rule
                    or "drivers" not in domains or (fail_points.CONFIGURE in rule["commands"] and
                        not any(c.startswith(sources.FAIL_COMMAND + "#") for c in rule["evidence"]))):
                raise ValueError(f"invalid driver control authority for {key}")
        elif rule.get("witness") == uri_parser.PROFILE:
            if rule["layer"] != "client" or rule["commands"] or "sourceReview" in rule:
                raise ValueError(f"invalid local driver rule {key}")
        elif "witness" in rule and (rule["witness"] not in ("driver-model", "pool-events", driver_helpers.SUITE)
                                    or rule["layer"] != "client"
                                    or "sourceReview" in rule):
            raise ValueError(f"invalid witness profile for {key}")
        if not controls and required[rule["layer"]] not in domains:
            raise ValueError(f"missing authority for {key}")
        for citation in rule["evidence"]:
            if (citation.startswith("manual/reference/operator/aggregation/changeStreamSplitLargeEvent.txt#")
                    and rule["commands"] and not {"aggregate", "getMore", "killCursors"}.intersection(rule["commands"])):
                raise ValueError(f"change stream stage cited outside a watch in {key}")
            check_evidence(citation, files, docs, driver, limits)
        rules[key] = rule
    for citation in serializers:
        check_evidence(citation, files, docs, driver, limits)
    return rules


@lru_cache(maxsize=2)
def validate_offline(data, manifest, commands, bounds, reviews, serializers):
    """Cache successful validation within this process, keyed by all inputs."""
    files = sources.parse_manifest(manifest.decode())
    limits = {r["source"]: r["lines"] for r in map(json.loads, bounds.splitlines())}
    validate_rules(data, map(json.loads, commands.splitlines()), files, reviews,
                   limits=limits, serializers=serializers)


def rulebook(docs=None, driver=None, *, prerequisites=False):
    from mongo80.idl_callbacks import CALLBACKS
    from mongo80.idl_shapes import PARSERS
    shapes = (*PARSERS.values(), *CALLBACKS.values())
    serializers = tuple(dict.fromkeys(c for shape in shapes for c in shape.evidence))
    data = (sources.SPEC / ("prerequisites.json" if prerequisites else "rules.json")).read_bytes()
    reviews = tuple(ledger.fields.ROW_REVIEWS.items())
    if docs is not None or driver is not None:
        # Re-extraction always checks each cited line against the full sources.
        return validate_rules(data, sources.rows("commands"), sources.manifest(), reviews,
                              docs=docs, driver=driver, serializers=serializers)
    inventory = sources.SPEC / "inventory"
    validate_offline(data, (sources.SPEC / "sources.sha256").read_bytes(),
                     (inventory / "commands.jsonl").read_bytes(),
                     (inventory / "source_lines.jsonl").read_bytes(), reviews, serializers)
    # Test callers can mutate a returned rule without affecting other callers.
    return {r["id"]: r for r in json.loads(data)}


def driver_events(plan, step, seen, drops):
    summary = "client.sorted_reply" in step.rules
    compact = "client.qe_compact_apm" in step.rules
    if compact:
        from mongo80.terms import ok
        expected = [{"name": e["name"], "reply": ok()} for e in step.expect.fields["events"]]
        if (summary or type(plan) is not queryable.Program or plan.profile != queryable.PROFILE
                or step.request.get("observeWriteResult") is not True or not expected
                or step.request["api"] not in ("mongoc_collection_insert_one", "mongoc_database_command_simple")
                or step.expect.fields.get("succeeded") != expected):
            raise ValueError("invalid compaction success events")
    elif (summary != ("observeWriteResult" in step.request) or summary != ("succeeded" in step.expect.fields)
            or summary and (step.request["observeWriteResult"] is not True
                            or step.command not in ("update", "bulkWrite")
                            or len(step.expect.fields["succeeded"]) != 1
                            or any(k in step.request for k in ("observeCursor", "observeStream", "observeTimes")))):
        raise ValueError("invalid sorted write reply observation")
    if "client.implicit" in step.rules and plan.profile != "replica":
        raise ValueError(f"{plan.name} uses the replica implicit session rule outside its profile")
    events = step.expect.fields["events"]
    gossip = session_gossip.RULE in step.rules
    clock = "client.clock_reply" in step.rules or gossip or session_heartbeat.ADVANCE in step.rules
    resume = any(k in step.rules for k in ("client.stream_resume", stream_expired.START,
                                           stream_expired.RESUME, stream_members.RESUME))
    stream = resume or bool({stream_positions.PAGE, stream_initial.REOPEN, stream_expired.OPEN, stream_expired.MIDDLE,
                             stream_routed.PAGE, "client.stream_watch", "client.database_watch", "client.cluster_watch",
                             "client.stream_event", "client.stream_empty"}.intersection(step.rules))
    routed_watch = plan.profile == replica.ROUTER and (
        watch_catalog.SHARD in step.rules or plan.name.startswith(stream_routed.PREFIX))
    member_watch = plan.profile == replica.VOTERS and plan.name.startswith(stream_members.PREFIX)
    limit_cursor = limit_cases.BATCHES in step.rules
    cursor = "client.series_cursor" in step.rules or limit_cursor
    if (cursor != ("observeCursor" in step.request) or cursor and (
            stream or clock or step.request["observeCursor"] is not True
            or step.request["api"] != "mongoc_collection_find_with_opts"
            or len(step.expect.fields.get("batches", ())) != len(events)
            or not events or not limit_cursor and len(events) != 2
            or limit_cursor and plan not in stable_client.ordinary(limit_cases.clients())
            or [e["name"] for e in events] != ["find", *(["getMore"] * (len(events) - 1))])):
        subject = "limit cursor" if limit_cursor else "measurement cursor"
        raise ValueError(f"{plan.name} incomplete {subject} observations")
    if ((stream or cursor) != ("batches" in step.expect.fields) or stream != ("observeStream" in step.request)
            or stream and (len(step.expect.fields["batches"]) != (2 if resume else 1)
                           or plan.profile != "replica" and not (routed_watch or member_watch) or clock)):
        raise ValueError(f"{plan.name} incomplete change stream observations")
    seed = plan.profile == replica.SHARD_ROUTERS and shard_transactions.SEED in step.rules and step.command == "find"
    lag = type(plan) is isolation_client.Program and isolation_client.WRITE in step.rules and step.command == "insert"
    if (clock != ("clocks" in step.expect.fields) or clock != ("observeTimes" in step.request)
            or clock and (len(step.expect.fields["clocks"]) != len(events)
                          or plan.profile != "replica" and not (seed or lag or gossip and plan.profile == replica.ROUTER))):
        raise ValueError(f"{plan.name} incomplete logical clock observations")
    optional = [i for i, event in enumerate(events) if type(event) is IfPresent]
    duplicate_page = (bulk_duplicates.RULE in step.rules and step.request.get("ordered") is False
                      and bulk_duplicates.registered(plan))
    if optional != ([1] if resume or watch_resume.REOPEN in step.rules or duplicate_page else
                    [2] if "client.read_more_loss" in step.rules else []):
        raise ValueError(f"{plan.name} invalid optional command event")
    names = [(e.pattern if type(e) is IfPresent else e)["name"] for e in events]
    checks = {"client.retry_lost": (True, False, [step.command] * 2),
              transaction_commit_loss.LOSS: (False, False, ["commitTransaction"] * 2),
              "client.stream_resume": (False, False, ["getMore", "killCursors", "aggregate", "getMore"]),
              "client.read_retry": (False, True, [step.command] * 2),
              "client.read_disabled": (False, False, ["find"]),
              "client.read_more_loss": (False, True, ["find", "getMore", "killCursors"])}
    selected = set(step.rules).intersection(checks)
    loss = "dropReply" in step.request
    if len(selected) != int(loss) or loss != ("interruptedReply" in step.expect.fields):
        raise ValueError(f"{plan.name} incomplete reply-loss rule")
    if loss:
        drops += 1
        key = selected.pop()
        command = "getMore" if key == "client.read_more_loss" else step.command
        if (drops > 1 or plan.profile != "replica" or command in seen
                or step.request["dropReply"] != command
                or (plan.retry_writes, plan.retry_reads, names) != checks[key]):
            raise ValueError(f"{plan.name} invalid reply-loss schedule")
    seen.update(names)
    return drops


def recovery_boundary(plan, index):
    if (index and type(plan.steps[index - 1].expect) is InterruptCommit
            and plan in interrupted_commits()):
        # The two preceding flushes protect the starting balances. The
        # dispatch has no observable outcome until the recovery snapshot.
        return
    if plan.profile == lifecycle.PROFILE and index == 2 and plan == lifecycle.recovery():
        # The preceding step verifies a clean process exit and flush.
        return
    # The two process-settings schedules test reset. The unflushed
    # oplog experiment explicitly allows either capacity after interruption.
    if plan in (*settings.recovery(), configured.startup(True), oplog.recovery()):
        return
    if index:
        previous = plan.steps[index - 1]
        cmd = previous.request
        concern = cmd.get("writeConcern", {})
        flushed = ("storage.flush" in previous.rules and previous.command == "fsync"
                   and cmd.get("$db") == "admin" and cmd.get("lock", False) is False)
        journaled = ("storage.journal" in previous.rules and previous.command in ("insert", "update", "delete")
                     and type(concern.get("w")) is int and concern["w"] == 1 and concern.get("j") is True)
        if ((flushed or journaled) and type(previous.expect) is Contains
                and previous.expect.fields.get("ok") == Number(1)
                and "writeConcernError" in previous.expect.absent):
            return
    raise ValueError(f"missing recovery boundary in {plan.name}")


@cache
def compressor_cases(layer):
    module = {"wire": wire_compression, "client": client_compression}[layer]
    plans = (*module.histories(), *module.extended())
    if layer == "client":
        plans = (*plans, *message_sections.histories(), *message_inputs.histories(), *compression_ping.histories())
    if layer == "wire":
        control, = (p for p in declared_hello.histories(driver=False) if "compression" in p.steps[0].request)
        plans = (*plans, control, api_stable_hello.ordinary("compression", driver=False))
    cases = {p.name: p for p in plans}
    if len(cases) != len(plans):
        raise ValueError("repeated compressor profile and offer")
    return cases


def registered_environment(plan):
    from mongo80.terms import same_pattern
    return type(plan) is handshake_env.Program and any(
        s.name == plan.name and same_pattern(plan, s)
        for s in (*handshake_env.histories(), *handshake_env.agent_histories()))


def registered_compression(plan, layer):
    from mongo80.terms import same_pattern
    return same_pattern(plan, compressor_cases(layer).get(plan.name))


@cache
def interrupted_commits():
    return (*transfer_restart.histories(), *transfer_restart.single_member())


@cache
def transfer_cases():
    return tuple(transfer_loss.histories())


@cache
def handoff_cases():
    return tuple(transfer_handoff.histories())


@cache
def router_watches():
    return {p.name: p for p in stream_sharding.switches()}


@cache
def rejected_grid_uploads():
    return (*grid_rejection.histories(), *grid_rejection.abort_histories())


@cache
def permitted_transactions(layer, sharded):
    """Build fresh allowlists independently of the schedules submitted to validate()."""
    if sharded:
        if layer == "client":
            return (*stable_client.ordinary(shard_transactions.clients()),
                    *stable_client.ordinary(participant_lookup.clients()), *transfer_cases())
        return (*shard_transactions.histories(), *shard_transactions.recovery(),
                *shard_statistics.histories(), *participant_lookup.histories(), *interrupted_commits())
    existing = routed_txn.clients() if layer == "client" else routed_txn.histories()
    return (*existing, *api_stable_txn.histories(driver=layer == "client"))


@cache
def router_recoveries():
    return (*routed_txn.recoveries(), *shard_transactions.recovery())


@cache
def replica_restarts():
    return (query_settings.recovery(), oplog.recovery(), oplog.recovery(flush=True), *oplog.orderly(),
            cluster_parameters.recovery(), default_propagation.recovery(), session_store.synced(True), owners.recovery(),
            *dedicated_load.recovery(), *dedicated_ranges.recovery(), *dedicated_auto.recovery(),
            *dedicated.recovery(), dedicated_writes.recovery(), *jumbo.recovery(),
            *shard_transactions.recovery(), *interrupted_commits(),
            collection_move.move(restart=True), partition_moves.recovery(),
            partition_drain.recovery(), partition_pause.recovery(),
            partition_admission.recovery(), partition_indexes.recovery(), owner_indexes.recovery(),
            index_removal.recovery(), *index_cleanup.recovery(),
            partition_reduce.history(reopen=True))


@cache
def applied_cases():
    return {p.name: p for p in applied_defaults.histories()}


@cache
def read_admission_cases():
    return {p.name: p for p in read_admission.histories()}


@cache
def member_cases():
    """Rebuild independent reference schedules once for the config member checks."""
    plans = (routing_admin.refresh("member", True), routing_admin.cleanup(),
             routing_admin.cleanup_ordinary(), api_exclusions.router(),
             *bucket_rewrites.histories(), *sample_markers.original_cases(),
             *placement_versions.histories(), *participant_options.histories(),
             *shared_arguments.histories())
    by_name = {p.name: p for p in plans}
    if len(by_name) != len(plans):
        raise ValueError("duplicate config member schedule")
    return by_name


@cache
def cluster_maintenance():
    return (routing_admin.registration(), routing_admin.dedicated(), owners.bootstrap(),
            registration_option_pairs.register(),
            *shard_admission.histories()[1:],
            migration_fields.destination(), api_exclusions.cluster(), result_cases.occupied(),
            command_aliases.remove(),
            owners.drain(), owners.drain(paused=True), *drain_last.histories(),
            *dedicated.histories(), *dedicated.recovery(),
            *dedicated_load.histories(), *dedicated_load.recovery(),
            *dedicated_ranges.histories(), *dedicated_ranges.recovery(),
            *dedicated_auto.histories(), *dedicated_auto.recovery(), partition_distribution.waiting(),
            partition_distribution.waiting(uniform=True),
            *partition_drain.histories(), partition_drain.recovery(),
            *partition_pause.histories(), partition_pause.recovery(),
            *dedicated_writes.histories(), dedicated_writes.recovery(), transfer_handoff.bootstrap())


@cache
def paired_schedules(layer):
    """Regenerate the permitted schedules once independently of the submitted plans."""
    if layer == "wire":
        return (*owners.histories(), *drain_last.histories(), owners.recovery(), *dedicated.histories(), *dedicated.recovery(),
                concern_options.primary(pair=True), collection_move.move(cancel=True, admission=True),
                *routed_concerns.histories(), default_admission.shards(), *backup_barriers.paired(),
                api_exclusions.cluster(), api_exclusions.primary(), required_api.members(), *result_cases.paired(),
                *dedicated_load.histories(), *dedicated_load.recovery(),
                *dedicated_ranges.histories(), *dedicated_ranges.recovery(),
                *dedicated_auto.histories(), *dedicated_auto.recovery(),
                *dedicated_writes.histories(), dedicated_writes.recovery(), *jumbo.histories(), *jumbo.mixed(),
                *jumbo.recovery(),
                *permitted_transactions(layer, True),
                *partitions.histories(), *partition_batches.histories(), *metadata_indexes.histories(),
                *shard_quantiles.histories(),
                shard_samples.history(),
                *partition_moves.histories(), partition_moves.recovery(),
                *move_option_pairs.histories(driver=False),
                *declared_routing_booleans.paired(driver=False),
                *recipient_option_pairs.histories(driver=False),
                *registration_option_pairs.paired(driver=False),
                *partition_distribution.histories(),
                *partition_drain.histories(), partition_drain.recovery(),
                *partition_pause.histories(), partition_pause.recovery(),
                *partition_cleanup.histories(),
                *migration_fields.paired(),
                *command_aliases.paired(),
                *shard_streams.paired(), declared_queries.targeted(), *routed_restart.paired(), *stream_sharding.paired(),
                shared_arguments.member_info(),
                version_phases.sequence(),
                applier_tasks.moving(), applier_tasks.movement(),
                *partition_admission.histories(), partition_admission.recovery(),
                *partition_indexes.histories(), partition_indexes.recovery(),
                *owner_indexes.histories(), owner_indexes.recovery(),
                *index_removal.histories(), index_removal.recovery(),
                *index_cleanup.histories(), *index_cleanup.recovery(),
                *index_outage.histories(restore=False), *index_outage.histories(restore=True),
                *cursor_outage.histories(), cursor_outage.recovery(),
                outage.loss(), outage.loss(restore=True), collection_move.move(), collection_move.move(cancel=True),
                collection_move.move(restart=True), *interval_moves.histories(), *partition_growth.histories(),
                partition_atomic.history(), partition_reduce.history(), partition_reduce.history(reopen=True))
    regular = [*owners.clients(), *shard_transactions.clients(), *participant_lookup.clients(),
               *move_option_pairs.histories(driver=True),
               *declared_routing_booleans.paired(driver=True),
               *recipient_option_pairs.histories(driver=True),
               *registration_option_pairs.paired(driver=True),
               collection_move.client(), *shard_quantiles.clients(),
               shard_samples.client(),
               *partition_batches.clients(), interval_moves.client(), partition_growth.client(),
               partition_atomic.client(), partition_reduce.client(), owner_indexes.client(), index_removal.client()]
    return (*transfer_cases(), *cursor_outage_client.histories(), *api_primary.histories(),
            *stable_client.ordinary(regular))


def published_collection_bulks():
    vectors = sources.rows("collection_batches")
    return list(stable_client.ordinary(collection_bulk.published(row) for row in vectors))


def runner_crud_cases():
    return list(stable_client.ordinary(runner_crud.compile_program(row) for row in sources.rows("runner_crud")))


def literal_key_cases():
    return list(stable_client.ordinary(stored_keys.histories(sources.rows("stored_keys"))))


def update_cases():
    return list(stable_client.ordinary(update_programs.histories(sources.rows("update_programs"))))


def silent_hint_cases():
    return list(stable_client.ordinary(silent_hints.published(v) for v in sources.rows("silent_hints")))


def preferred_outputs():
    return list(stable_client.ordinary(preferred_output.histories(sources.rows("preferred_outputs"))))


def published_examples(clients, programs, entries):
    """Bind every extra predicate to one source pointer and one public call."""
    wanted = Counter()
    for row, entry in zip(programs, entries, strict=True):
        for site in entry["sites"]:
            basis = site.get("basis", "").partition("/")[0]
            key = {"publishedOrder": snapshot_programs.EXAMPLE, "publishedChoice": collection_bulk.EXAMPLE}.get(basis)
            if key:
                wanted[row["history"], entry["suite"], site["path"], key] += 1
    actual, plans = Counter(), []
    for plan in clients:
        selected = False
        for step in plan.steps:
            keys = {snapshot_programs.EXAMPLE, collection_bulk.EXAMPLE}.intersection(step.rules)
            if type(step) is PublishedCall:
                if keys != {step.example_rule} or list(handles(step.example)):
                    raise ValueError("expected a ground published predicate with one rule")
                actual[plan.name, step.suite, step.path, step.example_rule] += 1
                selected = True
            elif keys:
                raise ValueError("published rule missing its separate predicate")
        if selected:
            plans.append(plan)
    if actual != wanted or any(n != 1 for n in actual.values()):
        raise ValueError("missing or duplicate published example predicate")
    return plans


def routed_choice(step, index, agreements):
    """The frozen routed watch chooses one closing boundary, never a new cursor."""
    cursor = step.expect.fields["cursor"]
    choice = cursor.fields["id"]
    if type(choice) is not OneOf:
        return step.expect
    agreements.setdefault(choice.agreement, []).append((index, len(choice.choices)))
    return routed_restart.without_agreement(step.expect)


def collection_choice(step, index, agreements):
    """Validate a ground branch on a C result without making it a request handle."""
    key = {"update": "reply", "find": "rows"}.get(step.command)
    choice = step.expect.fields.get(key)
    if (type(choice) is not OneOf or choice.agreement != collection_bulk.CHOICE
            or list(handles(choice, allow_agreement=True))):
        raise ValueError("invalid collection selection agreement")
    agreements.setdefault(choice.agreement, []).append((index, len(choice.choices)))
    return replace(step.expect, fields={**step.expect.fields, key: replace(choice, agreement=None)})


def monitored_write_predicate(step):
    """Validate both observations of one ground choice within a single C call."""
    predicate = deepcopy(step.expect)
    rows = predicate.fields["rows"]
    if type(rows) is not OneOf:
        return predicate
    _, done = predicate.fields["callbacks"]
    reply = done["calls"]["mongoc_apm_command_succeeded_get_reply"]
    cursor = reply.fields["cursor"]
    if (rows.agreement != monitored_writes.CHOICE or cursor.fields["firstBatch"] != rows
            or list(handles(rows, allow_agreement=True))):
        raise ValueError("invalid monitored write agreement")
    # Leave the actual execution predicate intact. Only these two positions
    # have been checked, so the ordinary handle audit still rejects any other.
    cursor.fields["firstBatch"] = predicate.fields["rows"] = replace(rows, agreement=None)
    return predicate


def published_api_cases():
    programs = api_programs.histories(sources.rows("api_programs"), sources.rows("stable"))
    return programs + [api_programs.transaction(v) for v in sources.rows("api_transactions")]


def monitored_cases():
    return [monitored_reads.published(v) for v in sources.rows("monitored_reads")]


def monitored_write_cases():
    return [monitored_writes.published(v) for v in sources.rows("monitored_writes")]


def monitored_batch_cases():
    return [monitored_batches.published(v) for v in sources.rows("monitored_batches")]


def command_log_cases():
    return [command_logs.published(v) for v in sources.rows("command_logs")]


def selection_cases():
    return [selection_logs.published(v) for v in sources.rows("selection_logs")]


def pooled_clients(profile=None):
    candidates = (*selection_cases(), *topology_events.histories(), *heartbeat_modes.histories(),
                  *topology_snapshots.histories(),
                  *topology_logs.histories(), *monitor_recovery.histories(), *primary_change.histories(),
                  session_heartbeat.history(True), session_checkout.history(), *monitor_progress.histories(),
                  *(p for p in session_reuse.histories() if type(p) is pool_settings.PoolHistory),
                  *pool_settings.histories(), *(p for p in certificate_users.settings() if p.pooled),
                  *(p for p in socket_timeouts.histories() if p.pooled))
    return [p for p in candidates if profile is None or p.profile == profile]


def check_certificate_client(plan):
    import contract_export
    candidates = (*certificate_users.all_clients(), *certificate_users.registrations())
    allowed = next((p for p in candidates if p.name == plan.name), None)
    if allowed is None or contract_export.canonical(contract_export.term(plan)) != contract_export.canonical(
            contract_export.term(allowed)):
        raise ValueError("unexpected certificate identity or deployment")


def check_topology_snapshots(plan):
    import contract_export
    if any("copyAt" in s.request or s.request["api"].startswith(topology_snapshots.PREFIX)
           for s in plan.steps):
        expected = next((p for p in topology_snapshots.histories() if p.name == plan.name), None)
        if expected is None or contract_export.canonical(contract_export.term(plan)) != contract_export.canonical(
                contract_export.term(expected)):
            raise ValueError("unregistered topology copy schedule")


def check_socket_timeouts(plan):
    import contract_export
    probes = type(plan) is socket_timeouts.Program or any(
        s.request.get("api") == socket_timeouts.SETTER or {"socketProbe", "checkReturn"}.intersection(s.request)
        for s in plan.steps)
    if probes:
        expected = next((p for p in socket_timeouts.histories() if p.name == plan.name), None)
        if expected is None or contract_export.canonical(contract_export.term(plan)) != contract_export.canonical(
                contract_export.term(expected)):
            raise ValueError("unregistered socket timeout program")


def check_session_order(plan):
    import contract_export
    ref = next((p for p in session_reuse.histories() if p.name == plan.name), None)
    if (ref is None or type(plan) is not type(ref)
            or contract_export.canonical(contract_export.term(plan)) != contract_export.canonical(contract_export.term(ref))):
        raise ValueError("unreviewed session pool order")


def check_pool_settings(plan):
    if plan.name == session_checkout.NAME or any("sessionTrials" in s.request or session_checkout.RULE in s.rules
                                                for s in plan.steps):
        if not session_checkout.registered(plan):
            raise ValueError("invalid pooled session operations")
        return
    if plan.name.startswith(session_reuse.PREFIX):
        return check_session_order(plan)
    if type(plan) is socket_timeouts.Program:
        return check_socket_timeouts(plan)
    # Native equality would permit True in place of an int32 slot or size.
    import contract_export
    reference = next((p for p in pool_settings.histories() if p.name == plan.name), None)
    if (type(plan) is not pool_settings.PoolHistory or reference is None
            or contract_export.canonical(contract_export.term(plan))
            != contract_export.canonical(contract_export.term(reference))):
        raise ValueError("unreviewed client pool schedule")


def discovery_log_cases():
    return [discovery_logs.published(v) for v in sources.rows("discovery_logs")]


def causal_cases():
    return list(stable_client.ordinary(causal_programs.program(row) for row in sources.rows("causal_programs")))


def snapshot_cases():
    programs = (snapshot_programs.compile_program(row)[0] for row in sources.rows("snapshot_programs"))
    return list(stable_client.ordinary(programs))


def snapshot_rejections():
    return [snapshot_errors.program(item) for item in sources.rows("snapshot_errors")]


def commit_cases():
    programs = (commit_programs.compile_program(item)[0] for item in sources.rows("commit_programs"))
    return list(stable_client.ordinary(programs))


def transaction_write_cases():
    programs = (transaction_writes.compile_program(item)[0] for item in sources.rows("transaction_writes"))
    return list(stable_client.ordinary(programs))


def overload_cases():
    return list(stable_client.ordinary(overload.compile_program(row) for row in sources.rows("overload")))


def overload_transactions():
    return list(stable_client.ordinary(overload_txn.compile_program(row)[0] for row in sources.rows("overload_txn")))


def pinning_cases():
    programs = [pinning.compile_program(row)[0] for row in sources.rows("pinning")]
    programs.extend(pin_statements.compile_program(row)[0] for row in sources.rows("pin_statements"))
    return list(stable_client.ordinary(programs))


def watch_cases():
    programs = [watch_programs.compile_program(row)[0] for row in sources.rows("watch_programs")]
    programs.extend(watch_failures.compile_program(row)[0] for row in sources.rows("watch_failures"))
    programs.extend(watch_scope.compile_program(row)[0] for row in sources.rows("watch_scope"))
    programs.extend(watch_resume.compile_program(row)[0] for row in sources.rows("watch_resume"))
    programs.extend(watch_changes.compile_program(row)[0] for row in sources.rows("watch_changes"))
    programs.extend(watch_catalog.compile_program(row)[0] for row in sources.rows("watch_catalog"))
    programs.extend(runner_watches.program(i)[0] for i in (0, 1))
    return list(stable_client.ordinary(programs))


def runner_reads():
    return list(stable_client.ordinary(runner_retries.read(i) for i in range(5)))


def published_retry_cases():
    programs = [retry_writes.compile_program(item) for item in sources.rows("retry_writes")]
    programs.extend(retry_batches.compile_program(item) for item in sources.rows("retry_batches"))
    programs.extend(retry_client_bulk.compile_program(item) for item in sources.rows("retry_client_bulk"))
    programs.extend(runner_retries.insert(i) for i in (3, 4, 5))
    return list(stable_client.ordinary(programs))


@cache
def concern_helper_cases():
    return {p.name: p for p in stable_client.ordinary(concern_helpers.clients())}


def concern_error_cases():
    programs = [concern_errors.compile_program(item) for item in sources.rows("concern_errors")]
    programs.extend(concern_catalog.compile_program(item) for item in sources.rows("concern_catalog"))
    programs.extend(concern_files.compile_program(item) for item in sources.rows("concern_files"))
    return list(stable_client.ordinary(programs))


def verify_cursor_outage(plan, *, iteration=False):
    from contract_export import canonical, term
    expected = next((p for p in cursor_outage_client.histories() if p.name == plan.name), None)
    if expected is not None and iteration:
        expected = cursor_outage_client.segments(expected)[2]
    if expected is None or canonical(term(plan)) != canonical(term(expected)):
        raise ValueError("invalid C cursor outage schedule")


def discovery_program(plan):
    if not (plan.name.startswith("driver-discovery-") or any(
            discovery_callbacks.RULES.intersection(s.rules) or "closeHello" in s.request
            or "closedHello" in s.expect.fields for s in plan.steps)):
        return False
    from contract_export import canonical, term
    expected = next((p for p in discovery_callbacks.histories() if p.name == plan.name), None)
    if expected is None or canonical(term(plan)) != canonical(term(expected)):
        raise ValueError(f"invalid discovery callback schedule in {plan.name}")
    return True


def native_required(plans):
    """Pooled authentication programs wrap the C calls in an observer schedule."""
    return any("api" in p.steps[0].request or getattr(p, "suite", None) == background_auth.SUITE
               for p in plans)


def encryption_required(plans):
    """Select the C adapter from actual programs, including focused suites."""
    return any(isinstance(p, (key_vault.Program, queryable.Program)) for p in plans)


def queryable_programs():
    from mongo80 import vault_prose
    return [*queryable.histories(sources.rows("qe_inputs")),
            vault_prose.application(vault_prose.fixture(sources.rows("vault_prose")))]


def vault_programs():
    from mongo80 import automatic_batches, auxiliary_process, kmip_transport, kms_tls
    from mongo80 import decrypt_events, kms, kms_inputs, rotation_failure, rotation_filters
    from mongo80 import vault_explicit, vault_prose, vault_rotation, vault_writes
    rows = sources.rows("vault_keys")
    examples = sources.rows("vault_prose")
    return [*key_vault.histories(rows), *vault_explicit.histories(rows), kms.invalid_local(rows),
            *automatic_batches.histories(), *auxiliary_process.histories(), *kms_tls.histories(),
            *kmip_transport.histories(), *kms_inputs.histories(),
            *vault_rotation.histories(rows), *rotation_filters.histories(rows), *rotation_failure.histories(rows),
            *vault_prose.histories(examples), *vault_writes.histories(rows), *decrypt_events.histories(examples)]


def voter_cases(model):
    return model.histories() if model in (sync_chaining, partition_source) else [model.history()]


def independent_review(step):
    """No published comparison can read values from another command."""
    terms = list(handles(step.review.expect))
    if not terms:
        return True
    # A simple-command failure compares the two codes in one C result.
    # check_public_result supplies an empty environment and discards it.
    same_reply = {"client.positive_skip": "client.constraint_zero", "client.map_finalizer": "client.map_null",
                  "client.required_bounds": "client.schema_limits", "client.payload_equality": "client.schema_types",
                  "client.payload_unindexed": "client.schema_types",
                  "client.modulus_rejection": "client.arithmetic_zero"}
    return (type(step) is ComparedCall and same_reply.get(step.review.rule) in step.rules
            and terms == [Bind("constraintCode", Kind.POSITIVE), Ref("constraintCode")])


@cache
def constraint_plans(layer):
    if layer == "wire":
        plans = operator_trials.histories()
    else:
        plans = stable_client.ordinary(operator_trials.clients())
    return {p.name: p for p in plans}


def validate(plans, rules, layer="wire"):
    names = set()
    vault = None
    encrypted = None
    used = Counter()
    batches = None
    argument_batches = None
    causal_cases_by_name = None
    snapshots = None
    commits = None
    downloads = None
    legacy_files = None
    acknowledgements = None
    published_retries = None
    overload_plans = None
    paired_plans = None
    published_watches = None
    monitored = None
    rejections = None
    api_cases = None
    analysis_cases = None
    paged_samples = None
    namespace_cases = None
    exports = {name for h in sources.rows("client") if h["via"] is not None for name in h["exports"]}
    for plan in plans:
        if not plan.steps or plan.name in names:
            raise ValueError(f"duplicate or empty history {plan.name}")
        names.add(plan.name)
        if (plan.name.removeprefix("driver-").startswith(null_upserts.PREFIX) or any(
                {null_upserts.SINGLE, null_upserts.CLIENT, null_upserts.INPUT, null_upserts.C_INPUT,
                 null_upserts.UPDATE, null_upserts.BULK}.intersection(s.rules) for s in plan.steps)
                ) and not null_upserts.registered(plan, layer == "client"):
            raise ValueError(f"invalid null identifier or replacement program in {plan.name}")
        if (plan.profile != replica.SHARDS and (plan.name.removeprefix("driver-") == "sample_repeat_series"
                or any("sample.page" in s.rules or "client.sample_batches" in s.rules for s in plan.steps))):
            from mongo80.terms import same_pattern
            if paged_samples is None:
                samples = (stable_client.ordinary(sampling_cases.clients()) if layer == "client"
                           else sampling_cases.histories())
                paged_samples = {p.name: p for p in samples}
            if not same_pattern(plan, paged_samples.get(plan.name)):
                raise ValueError(f"invalid sample batch history {plan.name}")
        if (plan.name.removeprefix("driver-").startswith(operator_trials.PREFIX)
                or any(isinstance(s, (operator_trials.Rejection, operator_trials.RejectedCall))
                       or any(k.startswith("limits.") or k in (operator_trials.CLIENT, operator_trials.DIRECT)
                              or k in operator_trials.CLIENT_RULES.values()
                              for k in s.rules)
                       for s in plan.steps)):
            from mongo80.terms import same_pattern
            if not same_pattern(plan, constraint_plans(layer).get(plan.name)):
                raise ValueError(f"invalid operator constraint history {plan.name}")
        discovery = layer == "client" and discovery_program(plan)
        if plan.name.removeprefix("driver-").startswith(namespace_errors.PREFIX) or any(
                {namespace_errors.CLIENT, namespace_errors.ROUTE_CLIENT}.intersection(s.rules)
                or any(k.startswith("namespace.") for k in s.rules)
                for s in plan.steps):
            from mongo80.terms import same_pattern
            if namespace_cases is None:
                namespace_cases = {p.name: p for routed in (False, True)
                                   for p in namespace_errors.selected(layer == "client", routed)}
            if not same_pattern(plan, namespace_cases.get(plan.name)):
                raise ValueError(f"invalid namespace rejection in {plan.name}")
        if layer == "client" and (plan.name.startswith(stream_members.PREFIX) or any(
                {"watchPreference", "observeWatchTarget"}.intersection(s.request)
                or set(stream_members.RULES).intersection(s.rules) for s in plan.steps)
                ) and not stream_members.registered(plan):
            raise ValueError(f"invalid watch server selection in {plan.name}")
        routed_stream = layer == "client" and (plan.name.startswith(stream_routed.PREFIX) or any(
            "awaitRoutedEvent" in s.request or set(stream_routed.RULES).intersection(s.rules) for s in plan.steps))
        if routed_stream and not stream_routed.registered(plan):
            raise ValueError(f"invalid routed change stream in {plan.name}")
        if layer == "client" and not routed_stream and (plan.name.startswith(stream_expired.PREFIX) or any(
                set(stream_expired.RULES).intersection(s.rules) for s in plan.steps)
                ) and not stream_expired.registered(plan):
            raise ValueError(f"invalid interrupted change stream batch in {plan.name}")
        if layer == "client" and (plan.name.startswith(stream_initial.PREFIX) or any(
                set(stream_initial.RULES).intersection(s.rules) for s in plan.steps)
                ) and not stream_initial.registered(plan):
            raise ValueError(f"invalid initial change stream batch in {plan.name}")
        if layer == "client" and (plan.name.startswith(aggregate_stream.PREFIX) or any(
                s.request.get("api") == "mongoc_collection_aggregate" and "keepCursor" in s.request
                for s in plan.steps)) and not aggregate_stream.registered(plan):
            raise ValueError("unregistered ordinary stream cursor")
        if layer == "client" and (plan.name.startswith(stream_deferred.PREFIX) or any(
                stream_deferred.SETTING in s.request or set(stream_deferred.RULES).intersection(s.rules)
                for s in plan.steps)) and not stream_deferred.registered(plan):
            raise ValueError(f"invalid change stream opening options in {plan.name}")
        if layer == "client" and not routed_stream and (plan.name.startswith(stream_positions.PREFIX) or any(
                set(stream_positions.RULES).intersection(s.rules) for s in plan.steps)
                ) and not stream_positions.registered(plan):
            raise ValueError(f"invalid change stream batch in {plan.name}")
        if layer == "client" and (plan.name.startswith(name_calls.PREFIX) or any(
                "inspectNamespace" in s.request or set(name_calls.RULES).intersection(s.rules)
                for s in plan.steps)) and not name_calls.registered(plan):
            raise ValueError(f"invalid namespace observation in {plan.name}")
        if layer == "client" and (plan.name.startswith(name_validation.PREFIX) or any(
                {"viaDatabase", "checkNames", "checkBucketName"}.intersection(s.request) or
                {name_validation.INVALID, name_validation.VALID, name_validation.CHECK,
                 name_validation.BUCKET_NAME, name_validation.BUCKET_SIZE, name_validation.BUCKET_FILE}.intersection(s.rules)
                for s in plan.steps)) and not name_validation.registered(plan):
            raise ValueError(f"invalid namespace check in {plan.name}")
        if layer == "client" and (plan.name == "driver-insert_validation_info" or
                plan.name.startswith((collection_validation.PREFIX, insert_details.PREFIX)) or any(
                {insert_details.WRITE, insert_details.SETUP, insert_details.EMPTY,
                 collection_validation.CHECK}.intersection(s.rules)
                for s in plan.steps)) and not insert_details.registered(plan):
            raise ValueError(f"invalid insert validation in {plan.name}")
        if layer == "client" and (plan.name.startswith(transaction_defaults.PREFIX) or any(
                transaction_defaults.WRITE in s.rules for s in plan.steps)
                ) and not transaction_defaults.registered(plan):
            raise ValueError(f"invalid transaction collection default in {plan.name}")
        if layer == "client" and (plan.name.startswith(("driver-generated_", "driver-cb_generated_")) or any(
                {generated_ids.WRITE, generated_ids.READ, generated_ids.MIXED, generated_ids.STORED}.intersection(s.rules)
                for s in plan.steps)) and not generated_ids.registered(plan):
            raise ValueError(f"invalid generated identifier in {plan.name}")
        if layer == "client" and (plan.name.startswith(bulk_namespace.PREFIX) or any(
                {bulk_namespace.SPLIT, bulk_namespace.STORED}.intersection(s.rules)
                for s in plan.steps)) and not bulk_namespace.registered(plan):
            raise ValueError(f"invalid bulk namespace in {plan.name}")
        if layer == "client" and (plan.name.startswith(bulk_silent.PREFIX) or any(
                {bulk_silent.REFUSE, bulk_silent.ALLOW, bulk_silent.STORED}.intersection(s.rules)
                for s in plan.steps)) and not bulk_silent.registered(plan):
            raise ValueError(f"invalid unacknowledged size check in {plan.name}")
        if layer == "client" and (plan.name.startswith(bulk_payload.PREFIX) or any(
                "checkAcknowledged" in s.request or {bulk_payload.WRITE, bulk_payload.UNACK, bulk_payload.COUNT,
                "client.bulk_precreate"}.intersection(s.rules) for s in plan.steps)) and not (
                    bulk_payload.registered(plan) or bulk_silent.registered(plan)):
            raise ValueError(f"invalid bulk payload in {plan.name}")
        if layer == "client" and (plan.name.startswith(bulk_oversize.PREFIX) or any(
                {bulk_oversize.RULE, "client.bulk_late_size", "client.bulk_late_prefix"}.intersection(s.rules)
                for s in plan.steps)) and not bulk_oversize.registered(plan):
            raise ValueError(f"invalid oversized client bulk in {plan.name}")
        if layer == "client" and (plan.name.startswith((bulk_counts.PREFIX, bulk_duplicates.PREFIX)) or any(
                "repeatModel" in s.request or "repeatPrefix" in s.request or "observeOperation" in s.request
                or bulk_counts.SPLIT in s.rules or bulk_duplicates.RULE in s.rules
                for s in plan.steps)) and not (bulk_counts.registered(plan) or bulk_duplicates.registered(plan)
                                             or bulk_oversize.registered(plan) or bulk_payload.registered(plan)
                                             or bulk_namespace.registered(plan)):
            raise ValueError(f"invalid repeated client bulk in {plan.name}")
        if layer == "client" and (type(plan) in (cursor_outage_client.Program, cursor_outage_client.Iteration)
                                  or plan.name.startswith("driver-cursor_outage_")
                                  or any(cursor_outage_client.RULES.intersection(s.rules)
                                         or "drainRemaining" in s.request for s in plan.steps)):
            verify_cursor_outage(plan)
        watch_rules = (watch_programs.RULES | watch_resume.RULES | watch_changes.RULES | watch_catalog.RULES
                       | {watch_failures.OPEN, watch_failures.TOKEN, watch_scope.ACTOR, watch_scope.SCOPE})
        catalog_txn = layer == "client" and (plan.name.startswith("driver-txn_runner_catalog_") or any(
            {runner_transactions.INVALID, runner_transactions.CREATE, runner_transactions.OBSERVER}.intersection(s.rules)
            for s in plan.steps))
        if catalog_txn and plan not in runner_transactions.histories():
            raise ValueError(f"invalid catalog transaction in {plan.name}")
        commit_loss = layer == "client" and (plan.name == transaction_commit_loss.NAME or any(
            transaction_commit_loss.LOSS in s.rules or transaction_commit_loss.OBSERVER in s.rules
            for s in plan.steps))
        if commit_loss and plan != transaction_commit_loss.history():
            raise ValueError(f"invalid commit reply loss in {plan.name}")
        count_view = layer == "client" and (plan.name == "driver-estimate_estimatedDocumentCount_5"
                                             or any(estimated.CLEAN in s.rules for s in plan.steps))
        if count_view and plan not in stable_client.ordinary(
                estimated.count_case(v) for v in sources.rows("published_reads") if v.get("source") == "view"):
            raise ValueError(f"invalid count view setup in {plan.name}")
        qe = plan.profile == replica.QUERYABLE or layer == "client" and queryable.applies(plan)
        if qe:
            from mongo80.terms import same_pattern
            if encrypted is None:
                choices = queryable_programs() if layer == "client" else [queryable.bootstrap()]
                encrypted = {p.name: p for p in choices}
            if not same_pattern(plan, encrypted.get(plan.name)):
                raise ValueError("unregistered Queryable Encryption program")
            if layer == "client" and any(key not in exports for s in plan.steps for key in apm.getters(s)):
                raise ValueError(f"unknown encryption callback call in {plan.name}")
        session_method = layer == "client" and session_methods.selected(plan)
        aborted_upload = layer == "client" and (plan.name == grid_abort.NAME or any(
            {"keepUploadId", "useUploadId"}.intersection(s.request) or grid_abort.RULE in s.rules for s in plan.steps))
        if aborted_upload and not grid_abort.registered(plan):
            raise ValueError("invalid GridFS abort schedule")
        if layer == "client" and (plan.name.startswith(grid_clock.PREFIX) or any(
                grid_clock.OPTION in s.request or grid_clock.TIME in s.rules for s in plan.steps)):
            if not grid_clock.registered(plan):
                raise ValueError("invalid GridFS clock observation")
        if session_method and not session_methods.approved(plan):
            raise ValueError("invalid session method schedule")
        primary_move = layer == "client" and (plan.name.startswith(api_primary.PREFIX)
                                             or any(api_primary.OBSERVER in s.rules for s in plan.steps))
        if primary_move and not api_primary.registered(plan):
            raise ValueError("invalid two-shard API primary move")
        priming = layer == "client" and distinct_priming.selected(plan)
        if priming and not distinct_priming.registered(plan):
            raise ValueError(f"invalid distinct priming in {plan.name}")
        watch = layer == "client" and not priming and not (catalog_txn or count_view or qe or session_method
                                           or aborted_upload or primary_move or commit_loss) and (
                                       plan.name.startswith("driver-stream_published_")
                                       or any(watch_rules.intersection(s.rules)
                                              or {"iterateWatch", "watchFault", "observeResume",
                                                  "watchSeries", "observeCleanup",
                                                  "watchUntilInvalidation"}.intersection(s.request)
                                              or (s.request.get("api") == "mongoc_client_new"
                                                  and type(plan) is not key_vault.Program) for s in plan.steps))
        if watch:
            if published_watches is None:
                published_watches = {p.name: p for p in watch_cases()}
            if plan != published_watches.get(plan.name):
                raise ValueError(f"invalid published watch in {plan.name}")
        transfer_faults = layer == "client" and any(
            "transferFaults" in s.request or "hiddenCommits" in s.expect.fields
            or "transferApplied" in s.expect.fields or transfer_loss.SOCKET in s.rules for s in plan.steps)
        handoff = plan.profile == replica.SHARD_ROUTERS
        if layer == "client" and any("disableFirstRouter" in s.request or "commitRoutes" in s.expect.fields
                                     or transfer_handoff.RECOVER in s.rules for s in plan.steps):
            if not handoff or plan not in handoff_cases():
                raise ValueError(f"invalid transfer handoff in {plan.name}")
        if transfer_faults and plan not in (handoff_cases() if handoff else transfer_cases()):
            raise ValueError(f"invalid transfer interruption in {plan.name}")
        if layer == "wire" and any(type(s.expect) is InterruptCommit
                                    or {transfer_restart.DISPATCH, transfer_restart.DISPATCH_ONE}.intersection(s.rules)
                                    for s in plan.steps):
            if plan not in interrupted_commits():
                raise ValueError(f"invalid interrupted commit schedule in {plan.name}")
        if layer == "wire" and any(commit_counts.RECOVER in s.rules or routed_txn.RECOVER in s.rules
                                   for s in plan.steps):
            if plan not in router_recoveries():
                raise ValueError(f"invalid router recovery schedule in {plan.name}")
        database_helpers = layer == "client" and database_api.authorized(plan)
        qualified = plan.name in ("driver-qualified_roles", "qualified_roles") or any(
            k.startswith(("client.qualified_", "role.qualified_")) for s in plan.steps for k in s.rules)
        if qualified:
            from mongo80.terms import same_pattern
            if not same_pattern(plan, qualified_roles.Scenario(layer == "client").finish()):
                raise ValueError(f"invalid qualified role schedule in {plan.name}")
        if plan.name.startswith(query_grants.PREFIX) or any(query_grants.IDENTITY in s.rules for s in plan.steps):
            from mongo80.terms import same_pattern
            if layer != "client" or not any(same_pattern(plan, p) for p in query_grants.histories()):
                raise ValueError("unregistered statistics privilege program")
        cursor_catalog = any("client.cursor_role_catalog" in s.rules for s in plan.steps)
        if cursor_catalog:
            from mongo80.terms import same_pattern
            name = plan.name.removeprefix("driver-cursor_roles_")
            if (layer != "client" or name not in cursor_roles.CASES
                    or not same_pattern(plan, cursor_roles.Membership().finish(name))):
                raise ValueError(f"invalid cursor role schedule in {plan.name}")
        if layer == "wire" and (plan.name.startswith("alias_") or any(
                type(s) is command_aliases.Alias or next(iter(s.request), None) in command_aliases.NAMES
                for s in plan.steps)):
            from contract_export import canonical, term
            expected = next((p for p in (*command_aliases.histories(), declared_placement.alias())
                             if p.name == plan.name), None)
            if expected is None or canonical(term(plan)) != canonical(term(expected)):
                raise ValueError(f"invalid command alias in {plan.name}")
        if plan.name.startswith("prepared_") or any(
                s.command == prepared.SETUP or any(key.startswith("prepared.") for key in s.rules)
                for s in plan.steps):
            from contract_export import canonical, term
            expected = next((p for p in prepared.histories() if p.name == plan.name), None)
            if plan.name.startswith(backup_barriers.PREFIX):
                expected = next((p for p in backup_barriers.conflicts()
                                 if p.name == plan.name), None)
            if plan.name == retry_timeouts.NAME:
                expected = retry_timeouts.history()
            if layer != "wire" or expected is None or canonical(term(plan)) != canonical(term(expected)):
                raise ValueError(f"invalid transaction preparation in {plan.name}")
        paired = plan.profile == replica.ROUTERS
        if layer == "client" and member_scan.selected(plan) and not member_scan.approved(plan):
            raise ValueError("invalid replica member scan")
        if handoff:
            from mongo80.terms import same_pattern
            allowed = (plan in handoff_cases() if layer == "client" else
                       same_pattern(plan, transfer_handoff.bootstrap()) or same_pattern(plan, router_watches().get(plan.name)))
            if not allowed:
                raise ValueError(f"invalid transfer handoff in {plan.name}")
        elif priming:
            pass  # Already checked both distinct targets and their order.
        elif layer == "client" and (plan.name.startswith(transaction_selection.PREFIX) or any(
                {"sampleRouters", "observeTxnHost"}.intersection(s.request)
                or {transaction_selection.DISCOVER, transaction_selection.NEW,
                    transaction_selection.OUTSIDE, "client.transaction_seed_router"}.intersection(s.rules)
                for s in plan.steps)):
            if not transaction_selection.registered(plan):
                raise ValueError("invalid two-router sample")
        elif paired or plan.name == replica.ROUTERS_INIT or any(
                isinstance(s, routed_txn.SecondRouter) or "route.second" in s.rules or "routerFault" in s.request
                for s in plan.steps):
            if paired_plans is None:
                allowed = ((*routed_txn.clients(True), *pinning_cases(), *pooled_clients(replica.ROUTERS))
                           if layer == "client" else (routed_txn.bootstrap(), *routed_txn.recoveries(),
                                                      default_admission.refresh()))
                paired_plans = {p.name: p for p in allowed}
            if plan != paired_plans.get(plan.name):
                raise ValueError(f"invalid two-router schedule in {plan.name}")
        elif layer == "wire" and (plan.name.startswith(("session_select_", "child_")) or
                                  any(key.startswith("child.") for s in plan.steps for key in s.rules)):
            from contract_export import canonical, term
            source = declared_transactions if plan.name.startswith(declared_transactions.PREFIX) else child_sessions
            cases = (api_stable_txn.histories(driver=False) if plan.name.startswith(api_stable_txn.PREFIX)
                     else source.histories())
            expected = next((p for p in cases if p.name == plan.name), None)
            if expected is None or canonical(term(plan)) != canonical(term(expected)):
                raise ValueError(f"invalid child session in {plan.name}")
        elif plan.name.startswith(("driver-txn_router_", "driver-txn_paired_router_", "transactions-route_")) or any(
                routed_txn.RULES.intersection(s.rules) or "observeRouter" in s.request
                or ("routerEvents" in s.expect.fields if layer == "client" else "recoveryToken" in s.request)
                for s in plan.steps):
            if plan not in permitted_transactions(layer, plan.profile == replica.SHARDS):
                raise ValueError(f"invalid router transaction in {plan.name}")
        if layer == "client" and (plan.name.startswith(("driver-overload_", "driver-txn_overload_")) or any(
                (overload.RULES | overload_txn.RULES).intersection(s.rules)
                or {"overloadFaults", "observeAttempts", "observeAttemptCursor"}.intersection(s.request)
                or {"attemptEvents", "overloadApplied"}.intersection(s.expect.fields) for s in plan.steps)):
            if overload_plans is None:
                overload_plans = {p.name: p for p in [*overload_cases(), *overload_transactions()]}
            if plan != overload_plans.get(plan.name):
                raise ValueError(f"invalid overload program in {plan.name}")
        if layer == "client" and (type(plan) is runner_sessions.Program or any(
                "interruptSession" in s.request or "interruptedCommand" in s.expect.fields
                or runner_sessions.STATE in s.rules or any(key in s.rules for key in runner_sessions.RULES)
                for s in plan.steps)):
            if plan not in runner_sessions.histories():
                raise ValueError(f"invalid runner session lifetime in {plan.name}")
        if layer == "client" and (plan.name.startswith("driver-runner_retry_read_")
                                  or any(runner_retries.READ in s.rules or "readFaults" in s.request
                                         or "readFaultsApplied" in s.expect.fields for s in plan.steps)):
            if plan not in runner_reads():
                raise ValueError(f"invalid runner read schedule in {plan.name}")
        if layer == "client" and (plan.name.startswith("driver-published_retry_")
                                  or any((retry_writes.RULES | retry_batches.RULES | retry_client_bulk.RULES)
                                         .intersection(s.rules)
                                         or "writeFaults" in s.request
                                         or {"writeFaultsApplied", "lostWriteReplies"}.intersection(s.expect.fields)
                                         for s in plan.steps)):
            if published_retries is None:
                published_retries = {p.name: p for p in published_retry_cases()}
            if plan != published_retries.get(plan.name):
                raise ValueError(f"invalid retryable write program in {plan.name}")
        if layer == "client" and (plan.name.startswith("driver-grid_runner_")
                                  or any(runner_grid.RULES.intersection(s.rules) for s in plan.steps)):
            if plan not in runner_grid.histories():
                raise ValueError(f"invalid runner bucket program in {plan.name}")
        elif layer == "client" and not aborted_upload and any(
                                     (concern_errors.RULES | concern_catalog.RULES | concern_files.RULES).intersection(s.rules)
                                     or "injectConcern" in s.request or "beforeConcern" in s.expect.fields
                                     or "concernEvent" in s.request
                                     or s.request["api"] == "mongoc_gridfs_bucket_open_upload_stream"
                                     for s in plan.steps):
            if acknowledgements is None:
                acknowledgements = {p.name: p for p in concern_error_cases()}
            if plan != acknowledgements.get(plan.name):
                raise ValueError(f"invalid write concern error program in {plan.name}")
        if layer == "client" and any(
                {transaction_faults.CLOSE, transaction_faults.NORETRY, transaction_faults.DIRTY,
                 transaction_faults.LABEL}.intersection(s.rules) or s.request.get("api") == transaction_faults.HAS_LABEL
                or "closeRequest" in s.request or "closedRequest" in s.expect.fields for s in plan.steps):
            if plan not in transaction_faults.histories():
                raise ValueError(f"invalid transaction connection loss in {plan.name}")
        if layer == "client" and not paired and not transfer_faults and any(
                {"client.commit_program", "client.commit_causal", "client.commit_unsatisfied",
                 "client.txn_bulk_first", "client.txn_bulk_concern", "client.txn_shared_number",
                 "client.txn_write_program"}.intersection(s.rules) or type(plan) is transaction_writes.WriteHistory
                or "inspectCommitLabels" in s.request or "commitLabels" in s.expect.fields for s in plan.steps):
            if commits is None:
                commits = {p.name: p for p in [*commit_cases(), *transaction_write_cases()]}
            if plan != commits.get(plan.name):
                raise ValueError(f"invalid commit program in {plan.name}")
        if layer == "client" and (plan.name == "driver-timed_explain" or any(
                {"client.explain_target", "client.explain_time"}.intersection(s.rules)
                for s in plan.steps)) and not explain.registered_timed(plan):
            raise ValueError(f"invalid timed explain in {plan.name}")
        snapshot_error = layer == "client" and not paired and any(snapshot_errors.RULE in s.rules
                                                   or (s.request["api"] == "mongoc_database_command_with_opts"
                                                       and not session_method
                                                       and "client.explain_time" not in s.rules
                                                       and overload.RUN not in s.rules
                                                       and not (watch and {watch_catalog.CATALOG,
                                                                          watch_catalog.SHARD}.intersection(s.rules)))
                                                   for s in plan.steps)
        if snapshot_error:
            if rejections is None:
                rejections = {p.name: p for p in snapshot_rejections()}
            if plan != rejections.get(plan.name):
                raise ValueError(f"invalid snapshot rejection in {plan.name}")
        if layer == "client":
            check_socket_timeouts(plan)
            check_topology_snapshots(plan)
        if layer == "client" and (type(plan) is pool_settings.PoolHistory
                                  or any({"poolSlot", "sessionTrials"}.intersection(s.request)
                                         or session_checkout.RULE in s.rules for s in plan.steps)):
            check_pool_settings(plan)
        if layer == "client" and (isinstance(plan, (monitored_batches.ClientDefault, selection_logs.Selection,
                                                   pool_settings.PoolHistory,
                                                   runner_cases.Program, runner_sensitive.Program)) or any(
                s.request["api"].startswith("mongoc_apm_") or s.request["api"] == apm.INSTALL
                or (not qe and s.request["api"].startswith(selection_logs.POOL)) or "secondaryTag" in s.request
                or "oidcCallbacks" in s.expect.fields
                or "selectionCheck" in s.request or "poolSlot" in s.request
                or "observeLifecycle" in s.request
                or "observeHeartbeats" in s.request or "deferWait" in s.request
                or "topologyLogs" in s.request or "ignoreMessages" in s.request or "prefixMessages" in s.request
                or {"observeIntervalMS", "monitorRecovery", "snapshotMonitor", "pairedCall",
                    "queuedCalls"}.intersection(s.request)
                or {"electionControl", "recordPrimary", "observeElection"}.intersection(s.request)
                or s.request["api"].startswith(command_logs.OPTIONS) or s.request["api"] == command_logs.SET
                or "observeLogs" in s.request or "logs" in s.expect.fields
                or "observeDiscovery" in s.request or "discovery" in s.expect.fields
                or command_logs.RULES.intersection(s.rules)
                or log_limits.FAILURE in s.rules or s.command == log_limits.INVALID
                or "observeApm" in s.request or any(k.startswith("client.apm_") for k in s.rules)
                for s in plan.steps)):
            if monitored is None:
                monitored = {p.name: p for p in (*apm.histories(), api_stable_hello.observed(),
                                                 balanced.client(), *monitored_cases(),
                                                 *balanced_logs.histories(), *oidc.histories(),
                                                 *monitored_write_cases(), *monitored_batch_cases(),
                                                 *command_log_cases(), *log_limits.histories(), *discovery_log_cases(),
                                                 *discovery_callbacks.histories(), *pooled_clients(),
                                                 *runner_cases.histories(), *runner_sensitive.histories())}
            if not snapshot_error and plan != monitored.get(plan.name):
                raise ValueError(f"invalid callback lifetime in {plan.name}")
            if any(key not in exports for s in plan.steps for key in apm.getters(s)):
                raise ValueError(f"unknown callback getter in {plan.name}")
        if layer == "client" and (plan.name.startswith(session_support.PREFIX) or any(
                {session_support.PROBE, session_support.IMPLICIT, session_support.PUBLIC}.intersection(s.rules)
                or "probeUnsupported" in s.request for s in plan.steps)):
            session_support.condition(plan)
        if layer == "client" and (type(plan) is monitor_progress.Progress or
                                  plan.name.startswith(monitor_progress.PREFIX) or
                                  any("signalWait" in s.request for s in plan.steps)):
            if not monitor_progress.registered(plan):
                raise ValueError("unregistered monitor progress schedule")
        if layer == "client" and (plan.name.startswith(session_heartbeat.PREFIX) or any(
                {session_heartbeat.RULE, session_heartbeat.POLL, session_heartbeat.ADVANCE,
                 session_heartbeat.SNAPSHOT}.intersection(s.rules) or "heartbeat" in getattr(s.expect, "fields", {})
                for s in plan.steps)):
            session_heartbeat.pooled(plan)
        if layer == "client" and (plan.name.startswith(session_gossip.PREFIX)
                                  or any(session_gossip.RULE in s.rules for s in plan.steps)):
            if not any(p.name == plan.name and same_pattern(plan, p) for p in session_gossip.histories()):
                raise ValueError("invalid session gossip pair")
        if layer == "client" and (plan.name.startswith(session_preference.PREFIX)
                or any({"cursorPreference", "observeCursorTarget", "observeCursorService"}.intersection(s.request)
                       or session_preference.RULE in s.rules for s in plan.steps)):
            if not session_preference.registered(plan):
                raise ValueError("unregistered session read preference")
        if layer == "client" and (plan.name.startswith(session_reuse.PREFIX) or any(
                "poolOrder" in s.request or {session_reuse.USED, session_reuse.UNUSED}.intersection(s.rules)
                for s in plan.steps)):
            check_session_order(plan)
        elif layer == "client" and (plan.name.startswith("driver-concern_") or any(
                "defaultCollectionReadConcern" in s.request or {"client.concern_reader",
                "client.concern_writer", "client.concern_read_reset"}.intersection(s.rules) for s in plan.steps)):
            from mongo80.terms import same_pattern
            if not same_pattern(plan, concern_helper_cases().get(plan.name)):
                raise ValueError(f"invalid collection concern schedule in {plan.name}")
        elif layer == "client" and any(
                {"client.snapshot_program", "client.snapshot_copy", "client.snapshot_write",
                 "client.snapshot_distinct"}.intersection(s.rules)
                or {"alternateSession", "reuseSnapshotTime", "saveSnapshotTime", "snapshotTime",
                    "observeSnapshot"}.intersection(s.request) or "snapshotReplies" in s.expect.fields
                or s.request.get("collectionWriteConcern") == snapshot_programs.MAJORITY for s in plan.steps):
            if snapshots is None:
                snapshots = {p.name: p for p in snapshot_cases()}
            if plan != snapshots.get(plan.name):
                raise ValueError(f"invalid snapshot session schedule in {plan.name}")
        causal_program = layer == "client" and not session_method and any(
            s.request["api"] == "mongoc_database_drop_with_opts" and concern_catalog.CATALOG not in s.rules or
            {"client.causal_program", "client.causal_groups", "client.causal_catalog",
             "client.causal_wildcard"}.intersection(s.rules) for s in plan.steps)
        if causal_program:
            if causal_cases_by_name is None:
                causal_cases_by_name = {p.name: p for p in causal_cases()}
            if plan != causal_cases_by_name.get(plan.name):
                raise ValueError(f"invalid causal program in {plan.name}")
        versioned_program = layer == "client" and any(
            {"client.api_program", "client.api_transaction"}.intersection(s.rules) for s in plan.steps)
        if versioned_program:
            if api_cases is None:
                api_cases = {p.name: p for p in published_api_cases()}
            if plan != api_cases.get(plan.name):
                raise ValueError(f"invalid versioned program in {plan.name}")
        if layer == "wire" and any(type(s) is exhaust.Turn or s.flags & exhaust.ALLOWED
                                   or "wire.exhaust" in s.rules or "exhaust.version" in s.rules
                                   or "exhaust.pair" in s.rules or "exhaust.await" in s.rules
                                   or "exhaust.cursor" in s.rules for s in plan.steps):
            if plan not in exhaust.histories() and not registered_compression(plan, layer):
                raise ValueError(f"invalid exhaust sequence in {plan.name}")
        if layer == "client" and any("client.exhaust" in s.rules or "client.exhaust_limit" in s.rules
                                     or "exhaust" in s.request.get("opts", {}) for s in plan.steps):
            if plan not in exhaust.clients():
                raise ValueError(f"invalid C exhaust sequence in {plan.name}")
        if plan.profile in boundaries.DEPTH_CONTROLS or layer == "wire" and any(type(s) is boundaries.Batch
                                   or "wire.batch_size" in s.rules
                                   or any(key.startswith("capacity.") for key in s.rules)
                                   for s in plan.steps):
            if plan not in boundaries.histories():
                raise ValueError(f"invalid capacity history in {plan.name}")
        callback_example = layer == "client" and type(plan) is runner_callbacks.Program
        if callback_example:
            if plan not in runner_callbacks.histories():
                raise ValueError(f"invalid runner callback program in {plan.name}")
        elif layer == "client" and (plan.name.startswith(transaction_rejections.PREFIX)
                                    or any(transaction_rejections.START in s.rules for s in plan.steps)):
            if not transaction_rejections.registered(plan):
                raise ValueError(f"invalid local transaction schedule in {plan.name}")
        elif layer == "client" and (type(plan) is client_settings.Settings or
                                  any({"settingsSlot", "modifySlot", "owner", "sessionSlot",
                                       "transactionSlot"}.intersection(s.request)
                                      for s in plan.steps)):
            if plan not in (client_settings.histories() + client_owners.histories() +
                            client_modify.histories() + client_txn_opts.histories()):
                raise ValueError(f"invalid settings lifetime in {plan.name}")
        if layer == "client" and any({"modelSlot", "modelSlots"}.intersection(s.request)
                or s.request["api"] in {"mongoc_index_model_new", "mongoc_index_model_destroy"}
                for s in plan.steps):
            if plan not in stable_client.ordinary(collection_api.histories()):
                raise ValueError(f"invalid index model lifetime in {plan.name}")
        if layer == "client" and any("cursorCopy" in s.request or
                                     s.request["api"] in ("mongoc_cursor_clone", "mongoc_cursor_get_host",
                                                          "mongoc_cursor_set_server_id", "mongoc_cursor_get_server_id")
                                     for s in plan.steps):
            if plan not in stable_client.ordinary(cursor_client.affinity()):
                raise ValueError(f"invalid cursor ownership in {plan.name}")
        if layer == "client" and (plan.name.startswith(setter_mapping.PREFIX) or any(
                setter_mapping.COMMAND in s.rules for s in plan.steps)) and not setter_mapping.registered(plan):
            raise ValueError(f"invalid cursor setter mapping in {plan.name}")
        if layer == "client" and any(s.request["api"] == "mongoc_cursor_new_from_command_reply_with_opts"
                                     for s in plan.steps):
            if plan != cursor_client.replies():
                raise ValueError(f"invalid cursor reply in {plan.name}")
        direct_client = layer == "client" and any(
            s.request["api"] in client_lifetime.APIS or "observeSelected" in s.request
            or s.request["api"] == client_lifetime.TARGET and "failPointControl" not in s.request
            for s in plan.steps)
        error_program = layer == "client" and client_errors.selected(plan)
        if layer == "client" and session_retire.applies(plan):
            if not session_retire.registered(plan):
                raise ValueError("invalid session retirement schedule")
        elif layer == "client" and (plan.name.startswith(session_fork.PREFIX) or any(
                {"forkSession", "forkIdentity"}.intersection(s.request) for s in plan.steps)):
            if not session_fork.registered(plan):
                raise ValueError("invalid forked session schedule")
        elif direct_client and plan.name.startswith(session_reuse.PREFIX):
            check_session_order(plan)
        elif direct_client and not session_method and not priming:
            if not error_program and not discovery and plan not in client_lifetime.histories():
                raise ValueError(f"invalid single-client lifetime in {plan.name}")
        elif layer == "client" and any(
                "repeatAppend" in s.request or "bulkHandle" in s.request or
                s.request["api"] == "mongoc_client_bulkwrite_new" or
                (s.request["api"].startswith(bulk_handles.PREFIX) and s.request["api"] != "mongoc_bulkwrite_execute")
                for s in plan.steps):
            if plan not in bulk_handles.histories() and plan not in update_cases():
                raise ValueError(f"invalid bulk handle lifetime in {plan.name}")
        elif layer == "client" and not qe and any("client.collection_choice" in s.rules or
                                       s.request["api"] == collection_bulk.CREATE or
                                       s.request["api"].startswith(collection_bulk.PREFIX) for s in plan.steps):
            argument_bulk = plan.name.startswith("driver-" + crud_pairs.PREFIX)
            if argument_bulk:
                if argument_batches is None:
                    table = crud_surface.index(sources.rows("crud_bindings"))
                    argument_batches = {p.name: p for p in crud_pairs.collection_batches(table)}
                if argument_batches.get(plan.name) != plan:
                    raise ValueError(f"invalid collection argument lifetime in {plan.name}")
            elif batches is None:
                batches = {p.name: p for p in (*collection_bulk.histories(), *published_collection_bulks(),
                                                *message_sections.histories(),
                                                *generated_ids.histories(),
                                                *collection_validation.histories(),
                                                *monitored_batch_cases(), *command_log_cases(), *selection_cases(),
                                                *literal_key_cases(), *update_cases(), *silent_hint_cases(), *runner_crud_cases(),
                                                *concern_error_cases(), *published_retry_cases(), *overload_cases())}
            if (not (argument_bulk or paired or versioned_program or causal_program or session_method)
                    and batches.get(plan.name) != plan):
                raise ValueError(f"invalid collection bulk lifetime in {plan.name}")
        elif layer == "client" and (type(plan) is descriptions.View
                                    or any(s.request["api"] in descriptions.APIS.values() for s in plan.steps)):
            if (not priming and not plan.name.startswith(transaction_selection.PREFIX)
                    and not member_scan.approved(plan)
                    and plan not in descriptions.clients() and plan not in stable_client.ordinary(cursor_client.affinity())
                    and plan not in discovery_log_cases()):
                raise ValueError(f"invalid description lifetime in {plan.name}")
        if layer == "client" and not callback_example and any(
                s.request["api"] == callback_client.API or "inspectInsert" in s.request
                or runner_callbacks.RULE in s.rules for s in plan.steps):
            if plan not in callback_client.histories():
                raise ValueError(f"invalid callback program in {plan.name}")
        if layer == "wire" and any(isinstance(s, hello_fields.LegacyGreeting) or "greeting.negotiate" in s.rules
                                   for s in plan.steps):
            from mongo80.terms import same_pattern
            if not any(same_pattern(plan, p) for p in hello_fields.negotiations()):
                raise ValueError("invalid hello negotiation sequence")
        if layer == "wire" and any(isinstance(step, legacy_hello.Greeting)
                                   or step.command in ("isMaster", "ismaster")
                                   or "wire.query_hello" in step.rules for step in plan.steps):
            if plan not in legacy_hello.histories():
                raise ValueError(f"invalid legacy handshake in {plan.name}")
        if layer == "client" and (isinstance(plan, ordinary_connection.Connection) or any(
                "observeBalance" in s.request or "greetings" in s.expect.fields or "pings" in s.expect.fields
                or {ordinary_connection.REJECT, ordinary_connection.ACCEPT}.intersection(s.rules) for s in plan.steps)):
            if plan not in (*ordinary_connection.histories(), balanced.client()) or type(plan.load_balanced) is not bool:
                raise ValueError("invalid load balancing client")
        explicit_codecs = plan.profile in wire_compression.CONFIGURED or plan.profile in compression_ping.ENABLED
        if layer == "client" and (type(plan) is handshake_env.Program or any(
                "initialHandshake" in s.expect.fields or handshake_env.RULES.intersection(s.rules) for s in plan.steps)):
            if not registered_environment(plan):
                raise ValueError(f"invalid handshake environment in {plan.name}")
        if layer == "client" and (explicit_codecs or type(plan) is not client_settings.Settings and any(
                s.request["api"] in client_compression.APIS or "transport" in s.expect.fields
                or any(r.startswith("client.codec_") for r in s.rules) for s in plan.steps)):
            if not registered_compression(plan, layer):
                raise ValueError(f"invalid C client compression history in {plan.name}")
        if layer == "wire" and (explicit_codecs or any(
                isinstance(s, (wire_compression.Packet, wire_compression.Stream)) or "compression" in s.request
                or wire_compression.RULES.intersection(s.rules) for s in plan.steps)):
            if not registered_compression(plan, layer):
                raise ValueError(f"invalid compression negotiation or framing in {plan.name}")
        if plan.profile not in ("standalone", "configured", "secure", scripting_cases.DISABLED, fusion_cases.PROFILE,
                                 *wire_compression.CONFIGURED, *compression_ping.ENABLED,
                                 catalog_storage.PROFILE, index_forms.PROFILE, external_pipes.PROFILE,
                                 query_telemetry.PROFILE, search_service.PROFILE, oidc.PROFILE,
                                 *replica.SETUPS, *rotation.MODES, replica.CERTS, replica.X509, lifecycle.PROFILE,
                                 measurements.DRIVER, *boundaries.DEPTH_CONTROLS):
            raise ValueError(f"unknown deployment {plan.profile}")
        if layer == "client" and api_uri.selected(plan):
            api_uri.option_text(plan)
        if plan.name.removeprefix("driver-") == api_read_fields.EMPTY_INPUT:
            from mongo80.terms import same_pattern
            if not same_pattern(plan, api_read_fields.empty_sources(driver=layer == "client")):
                raise ValueError("strict aggregate may only supply the empty source list")
        elif (plan.profile == external_pipes.PROFILE or plan.name.startswith("pipes_") or any(
                isinstance(s, external_pipes.Input) or external_pipes.OPTION in s.request for s in plan.steps)):
            from mongo80.terms import same_pattern
            feeds = declared_queries.feeds if plan.name.startswith(declared_queries.PREFIX) else external_pipes.histories
            expected = next((p for p in feeds() if p.name == plan.name), None)
            if layer != "wire" or not same_pattern(plan, expected):
                raise ValueError(f"invalid external data source in {plan.name}")
        if plan.name == maintenance.RETRY or any(type(s) is maintenance.Transition or maintenance.REPEAT in s.rules
                                                 for s in plan.steps):
            from mongo80.terms import same_pattern
            if layer != "client" or not same_pattern(plan, maintenance.retrying()):
                raise ValueError("invalid background compaction application")
        if plan.name.startswith(stream_sharding.PREFIX) or any(
                rule.startswith("shardwatch.") for s in plan.steps for rule in s.rules):
            from mongo80.terms import same_pattern
            expected = next((p for p in stream_sharding.histories() if p.name == plan.name), None)
            if layer != "wire" or not same_pattern(plan, expected):
                raise ValueError(f"invalid sharding watch in {plan.name}")
        if plan.name.startswith(routed_restart.PREFIX) or any(
                rule.startswith("rwatch.") for s in plan.steps for rule in s.rules):
            from mongo80.terms import same_pattern
            expected = next((p for p in routed_restart.histories() if p.name == plan.name), None)
            if layer != "wire" or not same_pattern(plan, expected):
                raise ValueError(f"invalid routed stream restart in {plan.name}")
        if any(isinstance(s, owners.PausedDrain) for s in plan.steps):
            from mongo80.terms import same_pattern
            original = drain_last.last_chunk(False) if plan.name == drain_last.ORDINARY else owners.drain(paused=True)
            if layer != "wire" or not same_pattern(plan, original):
                raise ValueError("invalid two-shard paused removal")
        if (plan.profile == search_service.PROFILE or plan.name.startswith("search_peer_")
                or any(isinstance(s, (search_service.Exchange, operator_trials.SearchCall)) for s in plan.steps)):
            from mongo80.terms import same_pattern
            expected = constraint_plans(layer).get(plan.name)
            if expected is None and layer == "wire":
                expected = next((p for p in (*search_service.histories(), operational_options.search())
                                 if p.name == plan.name), None)
            if expected is None and plan.name.removeprefix("driver-").startswith(search_option_pairs.PREFIX):
                candidates = search_option_pairs.histories(driver=layer == "client")
                if layer == "client":
                    candidates = stable_client.ordinary(candidates)
                expected = next((p for p in candidates if p.name == plan.name), None)
            if expected is None or not same_pattern(plan, expected):
                raise ValueError(f"invalid search peer in {plan.name}")
        if plan.profile == query_telemetry.PROFILE or plan.name.startswith(("stats_group_", "stats_cursor_", "stats_logging_")):
            from mongo80.terms import same_pattern
            choices = query_telemetry.histories()
            if layer != "wire" or not any(same_pattern(plan, h) for h in choices if plan.name == h.name):
                raise ValueError("invalid sampled statistics fixture")
        if plan.profile == index_forms.PROFILE or plan.name.startswith("stored_columns_"):
            from mongo80.terms import same_pattern
            if layer != "wire" or not any(same_pattern(plan, index_forms.columns(flag)) for flag in (False, True)):
                raise ValueError("invalid columnstore fixture")
        if plan.profile == catalog_storage.PROFILE or plan.name.startswith(
                ("record_ids_", "storage_temp_", declared_storage.PREFIX)):
            from contract_export import canonical, term as encode
            source = declared_storage if plan.name.startswith(declared_storage.PREFIX) else catalog_storage
            expected = next((p for p in source.histories() if p.name == plan.name), None)
            if expected is None or canonical(encode(plan)) != canonical(encode(expected)):
                raise ValueError(f"unregistered storage profile or command in {plan.name}")
        if plan.profile == fusion_cases.PROFILE or plan.name.startswith(("aggregate-fusion_", "driver-fusion_")):
            import contract_export
            options = stable_client.ordinary(fusion_cases.clients()) if layer == "client" else fusion_cases.histories()
            expected = next((p for p in options if p.name == plan.name), None)
            if expected is None:
                expected = constraint_plans(layer).get(plan.name)
            if (expected is None or contract_export.term(plan) != contract_export.term(expected)):
                raise ValueError(f"unregistered rank fusion profile or command in {plan.name}")
        if layer == "wire" and plan.profile == "secure" and any(
                s.command in ("createUser", "killAllSessions", "killAllSessionsByPattern")
                or "saslSupportedMechs" in s.request for s in plan.steps):
            from mongo80.terms import same_pattern
            if not any(same_pattern(plan, p) for p in (identity_options.secure(), command_directory.anonymous())):
                raise ValueError("unexpected private account projection")
        if (plan.name.startswith(("analyze_", "driver-analysis_command")) or
                any(type(s) is shard_analysis.Analyze or s.command == "analyzeShardKey" for s in plan.steps)):
            import contract_export
            if analysis_cases is None:
                options = (analysis_command.clients() if layer == "client" else
                           (*shard_analysis.histories(), *analysis_command.histories(), *analysis_workload.histories(),
                            operational_options.analysis(), result_cases.analysis(), *analysis_orphans.histories()))
                controls = (*declared_queries.histories(driver=layer == "client"),
                            *candidate_keys.histories(driver=layer == "client"))
                if layer == "client":
                    controls = stable_client.ordinary(controls)
                typed = [p for p in controls if any(s.command == "analyzeShardKey" for s in p.steps)]
                analysis_cases = {p.name: p for p in (*options, *typed)}
            allowed = analysis_cases.get(plan.name)
            if (plan != allowed or contract_export.canonical(contract_export.term(plan)) !=
                    contract_export.canonical(contract_export.term(allowed))):
                raise ValueError(f"invalid collection method history {plan.name}")
        if plan.profile == replica.X509 or type(plan) is certificate_users.Settings or any(
                s.command == "authenticate" or s.request.get("authMechanism") == certificate_users.MECHANISM
                or s.request.get("api") in ("mongoc_client_set_ssl_opts", "mongoc_client_pool_set_ssl_opts")
                or s.command == "createUser" and s.request.get("database") == certificate_users.EXTERNAL
                for s in plan.steps):
            if layer == "client":
                check_certificate_client(plan)
            else:
                from mongo80.terms import same_pattern
                allowed = (*certificate_users.histories(), *certificate_users.scoped_histories())
                if not any(p.name == plan.name and same_pattern(plan, p) for p in allowed):
                    raise ValueError("unexpected certificate identity or deployment")
        legacy = layer == "client" and (plan.name.startswith("driver-" + grid_files.PREFIX) or any(
            key.startswith("client.grid_files_") for s in plan.steps for key in s.rules))
        if legacy:
            if legacy_files is None:
                vectors = sources.rows("gridfs")
                legacy_files = {p.name: p for histories in (grid_files.histories, grid_edits.histories,
                                                            grid_streams.histories, grid_streams.saves)
                                for p in histories(vectors)}
            from mongo80.terms import same_pattern
            if not same_pattern(plan, legacy_files.get(plan.name)):
                raise ValueError(f"invalid GridFS file handle program in {plan.name}")
        elif layer == "client" and not session_method and any(grid_retries.SPECIAL.intersection(s.rules)
                                     or "findFaults" in s.request or "findFaultsApplied" in s.expect.fields
                                     or s.request["api"] == "mongoc_client_get_gridfs" and name_calls.GRID not in s.rules
                                     or s.request["api"].startswith("mongoc_gridfs_")
                                     and not s.request["api"].startswith("mongoc_gridfs_bucket_")
                                     for s in plan.steps):
            if downloads is None:
                downloads = {p.name: p for p in grid_retries.histories()}
            if plan != downloads.get(plan.name):
                raise ValueError(f"invalid GridFS lookup program in {plan.name}")
        if layer == "client" and any(k.startswith("client.grid_eq_") for s in plan.steps for k in s.rules):
            if plan not in stable_client.ordinary(grid_ids.histories()):
                raise ValueError(f"invalid GridFS equality program in {plan.name}")
        if layer == "client" and not legacy and (plan.name.startswith(grid_rejection.PREFIX) or any(
                "client.grid_validator" in s.rules or "client.grid_orphans" in s.rules for s in plan.steps)):
            from mongo80.terms import same_pattern
            if not any(p.name == plan.name and same_pattern(plan, p) for p in rejected_grid_uploads()):
                raise ValueError(f"invalid GridFS server rejection in {plan.name}")
        elif layer == "client" and (plan.name.startswith(grid_partial.PREFIX) or any(
                {"sourcePrefix", "destinationLimit", "firstWrite", "writeOffset", "writeCount"}.intersection(
                    s.request) for s in plan.steps)):
            from mongo80.terms import same_pattern
            valid = (*grid_partial.histories(), *grid_partial.block_histories())
            if not any(p.name == plan.name and same_pattern(plan, p) for p in valid):
                raise ValueError(f"invalid GridFS partial transfer in {plan.name}")
        elif layer == "client" and not legacy and (plan.name.startswith("driver-grid_copy_") or any(
                s.request["api"] in grid_copy.APIS or s.request["api"].startswith("mongoc_stream_file_")
                or "callerFile" in s.request or "useGenerated" in s.request for s in plan.steps)):
            if plan not in stable_client.ordinary(grid_copy.histories()):
                raise ValueError(f"invalid GridFS caller stream in {plan.name}")
        if plan.profile == measurements.DRIVER or any("client.series_write" in s.rules for s in plan.steps):
            expected = stable_client.ordinary(measurements.clients(sources.rows("time_series")))
            if layer != "client" or plan not in [p for p in expected if p.profile == measurements.DRIVER]:
                raise ValueError("unexpected historical measurement deployment")
        if layer == "client" and any(
                (s.request["api"] == collection_management.MODIFY and "owner" not in s.request and not session_method)
                or {"client.image_create", "client.collection_modify", "client.collection_violations",
                    "client.image_catalog"}.intersection(s.rules) for s in plan.steps):
            if plan not in stable_client.ordinary(collection_management.histories()):
                raise ValueError(f"invalid collection management program in {plan.name}")
        if plan.profile == lifecycle.PROFILE or any(
                s.command == "shutdown" or type(s.expect) is ProcessExit for s in plan.steps):
            allowed = ((*lifecycle.histories(), lifecycle.recovery(), operational_options.stop(),
                        operation_option_pairs.shutdown(), bson_option_values.stop())
                       if layer == "wire" else (lifecycle.denied(),))
            from mongo80.terms import same_pattern
            if not any(same_pattern(plan, approved) for approved in allowed):
                raise ValueError("unexpected private shutdown")
        if plan.profile == replica.CERTS or any(s.command == certificates.COMMAND for s in plan.steps):
            from mongo80.terms import same_pattern
            allowed = ((*certificates.histories(), operational_options.reload(), rotation_option_pairs.reload())
                       if layer == "wire" else (certificates.permissions(),))
            if not any(same_pattern(plan, expected) for expected in allowed):
                raise ValueError("unexpected private certificate operation")
        restricted = (restricted_admin.APPLY, restricted_admin.CLEANUP)
        if any(s.command in restricted or
               "api" in s.request and type(s.request.get("command")) is dict and
               next(iter(s.request["command"]), None) in restricted for s in plan.steps):
            allowed = ((restricted_admin.anonymous(), restricted_admin.malformed(), *oplog_replay.histories(),
                        concern_options.standalone("applyOps"), *catalog_storage.temporary(),
                        *declared_storage.histories(),
                        *named_concerns.replays(),
                        operational_options.replay(), operational_options.sharding(), reshard_recovery.history())
                       if layer == "wire"
                       else (restricted_admin.reader(),))
            from contract_export import canonical, term as encode
            if not any(p.name == plan.name and canonical(encode(p)) == canonical(encode(plan)) for p in allowed):
                raise ValueError("unexpected restricted administration request")
        if any(s.command in ("getAuditConfig", "setAuditConfig", "logApplicationMessage") for s in plan.steps):
            from mongo80.terms import same_pattern
            allowed = ((audit.configuration(), audit.community(), audit.no_role())
                       if layer == "wire" else (audit.denied(), audit.community_client()))
            if not any(same_pattern(plan, expected) for expected in allowed):
                raise ValueError("unexpected audit precondition")
        if plan.profile in rotation.MODES or any(s.command == "logRotate" for s in plan.steps):
            from mongo80.terms import same_pattern
            allowed = ((*rotation.histories(), *rotation.diagnostics(), *rotation_bson.histories(),
                        operational_options.rotate(),
                        rotation_option_pairs.logging()) if layer == "wire" else
                       tuple(stable_client.ordinary([rotation.client(), *rotation_bson.programs()])))
            if not any(p.name == plan.name and same_pattern(plan, p) for p in allowed):
                raise ValueError("unexpected private log rotation")
        if any("script.disabled" in s.rules or "client.no_script" in s.rules for s in plan.steps) and (
                plan.profile != scripting_cases.DISABLED):
            raise ValueError("disabled execution requires --noscripting")
        if isinstance(plan, preferred_output.Preferred) or any(
                "client.preferred_output" in s.rules or "ownerPreference" in s.request for s in plan.steps):
            if layer != "client" or (plan not in preferred_outputs() and
                                     plan not in stable_client.ordinary([collection_api.routed_count()])):
                raise ValueError("invalid owner preference program")
        elif not versioned_program and (plan.profile == replica.STORE or plan.name == "sessions-uid"
                                        or any("session.cached" in s.rules for s in plan.steps)
                                        or any("client.session_source" in s.rules for s in plan.steps)):
            allowed = ((session_store.bootstrap(), session_store.synced(), session_store.synced(True),
                        *session_store.unknowns(),
                        *(p for p in sessions.histories() if p.profile == replica.STORE))
                       if layer == "wire" else stable_client.ordinary(
                           estimated.session_case(v) for v in sources.rows("published_reads")
                           if v["suite"] == "db-aggregate"))
            from mongo80.terms import same_pattern
            if not any(p.name == plan.name and same_pattern(plan, p) for p in allowed):
                raise ValueError("invalid session store schedule")
        if plan.profile == replica.SAMPLING and (layer != "wire" or plan not in (
                observed_queries.bootstrap(), observed_queries.observe(), observed_queries.observe(True))):
            raise ValueError("invalid query sampling schedule")
        marked = any(sample_markers.WAIT in s.rules for s in plan.steps)
        if marked and (layer != "wire" or (plan not in sample_markers.cases() and plan != analysis_workload.measured())):
            raise ValueError("invalid explicit sample schedule")
        if plan.name == replica.ROUTER_INIT and plan != routing.bootstrap():
            raise ValueError("invalid config server bootstrap")
        if plan.profile == replica.PRESET or any("layout.control" in s.rules for s in plan.steps):
            from mongo80.terms import same_pattern
            if layer != "wire" or not any(same_pattern(plan, p) for p in resharding_fields.controlled()):
                raise ValueError("invalid preset resharding schedule")
        if plan.profile == replica.CANDIDATE or any(isinstance(s, shard_admission.ChangeRole) for s in plan.steps):
            from mongo80.terms import same_pattern
            if layer != "wire" or not any(same_pattern(plan, p) for p in shard_admission.histories()):
                raise ValueError("invalid prospective shard schedule")
        elif plan.profile == replica.SHARDS:
            from mongo80.terms import same_pattern
            if not any(p.name == plan.name and same_pattern(p, plan) for p in paired_schedules(layer)):
                raise ValueError("invalid two-shard schedule")
        elif not handoff and (plan.name == replica.SHARDS_INIT or any(isinstance(s, (owners.DataStep, outage.StopData))
                or any(k.startswith("owners.") or k == "client.owners" for k in s.rules)
                for s in plan.steps)):
            raise ValueError("second data member requires a two-shard profile")
        if any(s.command in (node_admin.FCV, node_admin.DROP) for s in plan.steps):
            schedules = ((*node_admin.histories(), *version_phases.histories(), operational_options.maintenance())
                         if layer == "wire" else node_admin.clients())
            extra = [admin_option_pairs.history(admin_option_pairs.connections, driver=layer == "client"),
                     declared_administration.confirmation(driver=layer == "client"),
                     bson_option_values.history(bson_option_values.admin, driver=layer == "client")]
            if layer == "client":
                extra = list(stable_client.ordinary(extra))
            from mongo80.terms import same_pattern
            if not any(p.name == plan.name and same_pattern(p, plan) for p in (*schedules, *extra)):
                raise ValueError("invalid private node administration schedule")
        if plan.profile == replica.VOTERS:
            allowed = (*voters.wire(), default_propagation.propagation(), *live_quorum.histories(), index_progress.history(),
                       replica_options.exercise(), replica_options.quorum(), *operation_option_pairs.builds(),
                       bson_option_values.quorum(), session_preference.bootstrap(),
                       *(p for m in VOTER_CONTROLS for p in voter_cases(m))) if layer == "wire" else (
                *stable_client.ordinary([voters.client()]), *stream_members.histories(),
                *session_preference.histories(), *session_preference.routers(),
                *pooled_clients(replica.VOTERS), *isolation_client.histories(), *member_scan.histories())
            from mongo80.terms import same_pattern
            if not any(p.name == plan.name and same_pattern(p, plan) for p in allowed):
                if plan.name == member_discovery.NAME:
                    raise ValueError("invalid member discovery schedule")
                raise ValueError("invalid three-voter schedule")
        elif (isinstance(plan, isolation_client.Program)
              or any(isinstance(step, (voters.MemberStep, isolation_client.Controlled)) for step in plan.steps)):
            raise ValueError("member addressing outside three-voter profile")
        if plan.name in applied_cases() or any(type(s) is applied_defaults.Application for s in plan.steps):
            from mongo80.terms import same_pattern
            if layer != "wire" or not same_pattern(plan, applied_cases().get(plan.name)):
                raise ValueError("invalid default concern schedule")
        if plan.name in read_admission_cases() or any("rc.seed" in s.rules for s in plan.steps):
            from mongo80.terms import same_pattern
            if layer != "wire" or not same_pattern(plan, read_admission_cases().get(plan.name)):
                raise ValueError("invalid read concern schedule")
        router_trial = plan.name.startswith("driver-" + monitored_router.PREFIX) or any(
            monitored_router.SCOPE in s.rules or monitored_router.STRICT in s.rules for s in plan.steps)
        if router_trial and (layer != "client" or not monitored_router.registered(plan)):
            raise ValueError("invalid monitored router schedule")
        if any(s.command in ("addShard", "removeShard", "transitionToDedicatedConfigServer") for s in plan.steps):
            from mongo80.terms import same_pattern
            if layer == "client":
                permitted = (next(stable_client.ordinary(registration_option_pairs.paired(driver=True))),)
            else:
                permitted = cluster_maintenance() if layer == "wire" else ()
            if not router_trial and not any(plan.name == case.name and same_pattern(plan, case) for case in permitted):
                raise ValueError("invalid private cluster maintenance schedule")
        if plan.profile == replica.SECURE and layer == "wire":
            from mongo80.terms import same_pattern
            permitted = (replica.secure_bootstrap(), command_directory.anonymous(replica.SECURE))
            if not any(same_pattern(plan, p) for p in permitted):
                raise ValueError(f"invalid secure replica setup in {plan.name}")
        cache_session = router_cache.registered(plan)
        if cache_session and layer != "client":
            raise ValueError("authenticated router cache requires the C driver")
        if plan.profile == replica.SECURE_ROUTER and not cache_session:
            from mongo80.terms import same_pattern
            permitted = ((command_directory.bootstrap(), command_directory.anonymous(replica.SECURE_ROUTER))
                         if layer == "wire" else (command_directory.anonymous_client(replica.SECURE_ROUTER),))
            if not any(same_pattern(plan, p) for p in permitted):
                raise ValueError(f"invalid secure router schedule in {plan.name}")
        if plan.profile == replica.AUTH_REPLICA and (layer != "wire" or plan != auth_retries.bootstrap()):
            raise ValueError("invalid authenticated control setup")
        if plan.profile == oidc.PROFILE or (layer == "client" and oidc.applies(plan)):
            from mongo80.terms import same_pattern
            if layer != "client" or not any(same_pattern(plan, p) for p in oidc.histories()):
                raise ValueError("invalid OIDC peer program")
        if not qe and (plan.profile in replica.VAULT_PROFILES or isinstance(plan, key_vault.Program)
                or any("client.vault_control" in s.rules for s in plan.steps)
                or layer == "client" and any("vault" in s.request or s.request["api"].startswith(key_vault.PREFIX)
                                              for s in plan.steps)):
            from mongo80.terms import same_pattern
            if vault is None:
                vault = {p.name: p for p in (vault_programs() if layer == "client" else key_vault.bootstraps())}
            if not same_pattern(vault.get(plan.name), plan):
                raise ValueError("invalid key vault history")
        if plan.profile == replica.AUTH_BALANCED and (layer != "wire" or plan != lb_programs.bootstrap()):
            raise ValueError("invalid authenticated router setup")
        if plan.profile == replica.BALANCED or any(
                isinstance(s, (balanced.Socket, balanced_disconnect.Disconnect)) for s in plan.steps):
            from mongo80.terms import same_pattern
            allowed = balanced.wire_cases() if layer == "wire" else [balanced.client(), *balanced_logs.histories()]
            if not any(same_pattern(plan, p) for p in allowed):
                raise ValueError("invalid load balanced endpoint history")
        # Only interrupt the write started by this exact private schedule.
        # No literal IDs, early handle references, or arbitrary kill requests.
        if (plan.name == monitored_interrupt.NAME or any(
                s.command == "killOp" or "interrupt.observe" in s.rules or monitored_interrupt.RULE in s.rules
                or isinstance(s, (monitored_interrupt.Observe, monitored_interrupt.Writer)) for s in plan.steps)):
            from mongo80.terms import same_pattern
            owned = (interrupt.interrupted(), operational_options.cancel(), result_cases.queues(),
                     operation_option_pairs.cancel(), bson_option_values.cancel())
            if layer == "client":
                owned = (monitored_interrupt.history(),)
            if layer not in ("wire", "client") or not any(same_pattern(plan, sample) for sample in owned):
                raise ValueError("invalid private interruption schedule")
        elif any("quorum.observe" in s.rules or "quorum.change" in s.rules for s in plan.steps):
            from mongo80.terms import same_pattern
            building = (*live_quorum.histories(), replica_options.quorum(), *operation_option_pairs.builds(),
                        bson_option_values.quorum())
            if layer != "wire" or not any(same_pattern(plan, sample) for sample in building):
                raise ValueError("invalid private index build schedule")
        elif plan.name == await_commit.NAME or any(type(s) is await_commit.Controlled for s in plan.steps):
            if layer != "wire" or not same_pattern(plan, await_commit.history()):
                raise ValueError("invalid awaitData schedule")
        elif any({*backup_barriers.DEADLINES, "backup.worker", "backup.queued"}.intersection(s.rules)
                 for s in plan.steps):
            from mongo80.terms import same_pattern
            if layer != "wire" or not any(same_pattern(plan, p) for p in backup_barriers.conflicts()):
                raise ValueError("invalid prepared backup schedule")
        elif not router_trial and any(getattr(s, "start_before", 0) or
                 {"reshape.observe", "reshape.local", "layout.clone"}.intersection(s.rules)
                 or s.command in ("commitReshardCollection", "abortReshardCollection", "abortMoveCollection",
                                  "abortUnshardCollection") for s in plan.steps):
            if layer != "wire" or plan not in (*redistribution.schedules(), redistribution.stop_unshard(),
                                              *admission.campaigns(), *redistribution.cloned(),
                                              *resharding_fields.active(), resharding_fields.submit("preset"),
                                              reshard_recovery.history(), ddl_backup.history(),
                                              collection_move.move(), collection_move.move(cancel=True),
                                              collection_move.move(restart=True), applier_tasks.movement()):
                raise ValueError("invalid private resharding schedule")
        accounts = set()
        local_logins = ({}, {})
        if layer == "wire" and (plan.name.startswith("stream_forced_")
                                or any(rule.startswith("force.") for step in plan.steps for rule in step.rules)):
            from mongo80.terms import same_pattern
            if not any(same_pattern(plan, sample) for sample in forced_stepdown.histories()):
                raise ValueError("invalid forced stepdown schedule")
        if (plan.name.removeprefix("driver-").startswith("topology_force_")
                or any(rule.startswith("reconfigure.") or rule == secondary_reconfiguration.CLIENT
                       for step in plan.steps for rule in step.rules)):
            from mongo80.terms import same_pattern
            expected = secondary_reconfiguration.histories(driver=layer == "client")
            if not any(same_pattern(plan, sample) for sample in expected):
                raise ValueError("invalid secondary reconfiguration schedule")
        if required_api.selected(plan) or any(
                "requireApiVersion" in s.request or type(s.request.get("command")) is dict
                and "requireApiVersion" in s.request["command"] for s in plan.steps):
            if not required_api.approved(plan):
                raise ValueError("invalid required API schedule")
        bound = {"member": Kind.STRING} if plan.profile in replica.SETUPS else {}
        if type(plan) is descriptions.View:
            bound[descriptions.ADDRESS.name] = descriptions.ADDRESS.kind
        if plan.profile == replica.VOTERS:
            discovery = plan.name == member_discovery.NAME or type(plan) is member_scan.Scan
            refs = member_discovery.HOSTS if discovery else (
                *voters.HOSTS, *voters.MEMBERS.values(), *voters.MEMBER_IDS.values())
            if plan.name == await_commit.NAME:
                refs = await_commit.HOSTS
            bound = {ref.name: ref.kind for ref in refs}
        if plan.profile in replica.ROUTED:
            bound["configConnection"] = Kind.STRING
        if plan.profile in replica.MULTI_SHARD:
            bound.update({ref.name: ref.kind for ref in (owners.HOST, owners.ADDRESS)})
        identities = set()
        silent = False
        seen_commands = set()
        drops = 0
        agreements = {}
        forwarded = plan.name.startswith(("forward_vars_", "forward_planner_", declared_any.FORWARDED))
        single_primary = plan.name == "wc_primary"
        if single_primary:
            from mongo80.terms import same_pattern
            if layer != "wire" or not same_pattern(plan, concern_options.primary()):
                raise ValueError("invalid single-shard cardinality schedule")
        if forwarded:
            from mongo80.terms import same_pattern
            originals = (declared_any.members() if plan.name.startswith(declared_any.FORWARDED)
                         else forwarded_options.histories())
            if layer != "wire" or not any(p.name == plan.name and same_pattern(p, plan) for p in originals):
                raise ValueError("invalid forwarded option schedule")
        checked_member = False
        for index, step in enumerate(plan.steps):
            if getattr(step, "on_member", False) and plan.profile not in (
                    *replica.MULTI_SHARD, replica.ROUTERS, replica.SECURE_ROUTER, replica.PRESET, *replica.PROXIED) and (
                    plan.profile != replica.ROUTER or layer != "wire"
                    or plan.name not in read_admission_cases() and plan.name not in applied_cases()
                    and not marked and not forwarded and not single_primary and not plan.name.startswith("prepared_")
                    and plan.name != replica.ROUTER_INIT and step.command != "shardingState"
                    and not checked_member):
                from mongo80.terms import same_pattern
                if (layer != "wire" or plan.profile != replica.ROUTER
                        or not same_pattern(plan, member_cases().get(plan.name))):
                    raise ValueError("invalid config member request")
                checked_member = True
            if layer == "client" and "clientSlot" in step.request:
                slot = step.request["clientSlot"]
                logins = local_logins[step.router if cache_session else 0]
                if priming:
                    if type(slot) is not int or slot != 1:
                        raise ValueError("invalid internal client for distinct")
                elif session_method:
                    second = {session_methods.FOREIGN, session_gridfs.HANDLES, session_watch.INVALID,
                              session_bulk.INVALID}
                    if type(slot) is not int or slot != 1 or not second.intersection(step.rules):
                        raise ValueError("invalid second session client")
                elif qe or type(plan) is key_vault.Program:
                    if type(slot) is not int or slot != 1:
                        raise ValueError("invalid encryption client slot")
                elif commit_loss:
                    if type(slot) is not int or slot != 1 or transaction_commit_loss.OBSERVER not in step.rules:
                        raise ValueError(f"invalid commit observer in {plan.name}")
                elif catalog_txn:
                    if type(slot) is not int or slot != 1 or runner_transactions.OBSERVER not in step.rules:
                        raise ValueError(f"invalid catalog observer in {plan.name}")
                elif primary_move:
                    if type(slot) is not int or slot != 1:
                        raise ValueError("invalid primary observer")
                elif watch:
                    if type(slot) is not int or slot != 1 or watch_scope.ACTOR not in step.rules:
                        raise ValueError(f"invalid watch writer in {plan.name}")
                elif (plan.profile != replica.SECURE and not cache_session
                        or type(slot) is not int or slot not in (1, 2)
                        or (step.request["api"] == secure.OPEN) != (slot not in logins)):
                    raise ValueError(f"invalid client slot in {plan.name}")
            if plan.profile in replica.TLS and layer == "wire" and step.reopen_before:
                raise ValueError("secure requests require a fresh TLS connection")
            if layer == "client" and step.request["api"] == secure.OPEN:
                req = step.request
                certificate = plan.profile == replica.X509 and "client.x509_open" in step.rules
                if not certificate and (plan.profile not in replica.TLS or step.command is not None
                        or set(req) - {"api", "authSource", "username", "authMechanism", "clientSlot"}
                        or req.get("authMechanism", secure.SHA256) != secure.SHA256
                        or (req.get("authSource"), req.get("username")) not in accounts):
                    raise ValueError("unregistered account or invalid client configuration")
                identity = (req["authSource"], certificate_users.SUBJECT if certificate else req["username"])
                slot = req.get("clientSlot", 0)
                logins = local_logins[step.router if cache_session else 0]
                if any(k != slot and identity == v for k, v in logins.items()):
                    raise ValueError(f"duplicate client identity in {plan.name}")
                logins[slot] = identity
            if step.command in ("createUser", "updateUser", "usersInfo"):
                setup = step.request if layer == "wire" else step.request["command"]
                external = plan.profile == replica.X509 and "client.x509_seed" in step.rules
                if database_helpers and step.request["api"] == "mongoc_database_add_user":
                    if type(setup.get("pwd")) is not FreshPassword or "mechanisms" in setup:
                        raise ValueError("database helper requires a fresh disposable input")
                    accounts.add((step.request["database"], setup["createUser"]))
                elif layer == "client" and plan.profile in replica.TLS and not external and not (
                        (database_helpers or cursor_catalog or qualified) and step.command == "usersInfo"):
                    if (step.command != "createUser" or type(setup.get("pwd")) is not FreshPassword
                            or setup.get("mechanisms") != [secure.SHA256]):
                        raise ValueError("secure credentials must use a fresh disposable input")
                    accounts.add((step.request["database"], setup["createUser"]))
                if (("pwd" in setup and type(setup["pwd"]) is not FreshPassword
                     or setup.get("showCredentials", False) is not False)
                        and not account_option_pairs.reviewed(plan, layer, step.command)):
                    raise ValueError(f"invalid public account metadata request in {plan.name}")
            if layer == "wire":
                replica_restart = step.reopen_before and plan.profile in replica.REOPEN
                if replica_restart and plan not in replica_restarts():
                    raise ValueError(f"invalid replica recovery in {plan.name}")
                rename_uuid = (step.preserve == ("original",) and bound.get("original") is Kind.UUID
                               and plan == renames.same("restart", occupied=True, restart=True))
                scan_token = (step.preserve == scan_resume.PRESERVE and plan == scan_resume.restart())
                if step.preserve and not (replica_restart or rename_uuid or scan_token) and (not step.reopen_before or step.command != "usersInfo"
                                      or not set(step.preserve) <= identities):
                    raise ValueError(f"invalid persistent identity in {plan.name}")
                if step.reopen_before:
                    recovery_boundary(plan, index)
                    bound = {name: bound[name] for name in step.preserve}
                    if replica_restart:
                        bound["member"] = Kind.STRING
                        if plan.profile == replica.SHARDS:
                            bound.update({ref.name: ref.kind for ref in (routing.CONFIG, owners.HOST, owners.ADDRESS)})
                    identities.intersection_update(bound)
                if type(step.expect) is OneOf and step.expect.agreement is not None:
                    name = step.expect.agreement
                    if (type(name) is not str or not name or step.pending or step.reopen_before
                            or list(handles(step.expect, allow_agreement=True))):
                        raise ValueError(f"invalid outcome agreement in {plan.name}")
                    agreements.setdefault(name, []).append((index, len(step.expect.choices)))
                if (not replica_restart and not {"interrupt.observe", "reshape.observe",
                                                  "reshape.local", "layout.clone", "reshape.ready"}.intersection(step.rules)
                        and (step.pending or {"stream.await", "expiry.await", "session.sync", *retention.WAITS,
                                              *observed_queries.WAITS, sample_markers.WAIT,
                                              sample_markers.READY, sample_markers.MEMBER}.intersection(step.rules))):
                    wait = (plan.profile in replica.SETUPS and not step.review and not step.flags
                            and not step.reopen_before and not step.sequence)
                    if {"maint.restart", "maint.immediate_stop"}.intersection(step.rules):
                        if plan not in (maintenance.background(), maintenance.background(reopen=True),
                                        maintenance.unchanged_options()):
                            raise ValueError(f"invalid background compaction transition in {plan.name}")
                    elif plan.profile == replica.BALANCED and plan.name != balanced.INIT:
                        if not wait or not any(same_pattern(plan, p) for p in balanced_disconnect.histories()):
                            raise ValueError("unregistered load balanced disconnect observation")
                    elif "backup.worker" in step.rules:
                        if not wait or plan.profile != replica.ROUTER or not step.on_member:
                            raise ValueError("invalid backup worker observation")
                    elif type(step) is shard_admission.ChangeRole:
                        if not wait or plan.profile != replica.CANDIDATE or step.command != "hello":
                            raise ValueError("invalid candidate primary wait")
                    elif plan.profile == replica.SHARDS and plan.name != replica.SHARDS_INIT:
                        if not wait or not (({"owners.complete", "owners.after_balance"}.intersection(step.rules)
                                             and step.pending == owners.ongoing())
                                            or step == dedicated.completion()
                                            or step == dedicated_auto.queued_completion()
                                            or step == dedicated_auto.moved()
                                            or plan.name == dedicated_auto.WATCH and step == dedicated_auto.deletion_task("ready")
                                            or plan.name == partition_drain.WATCH and step == partition_drain.left_task("ready")
                                            or partition_drain.WAIT in step.rules and step in (
                                                partition_drain.migrated(k) for k in partition_drain.LAYOUTS)
                                            or partition_pause.ROUND in step.rules and step in (
                                                s for i in (0, 1) for s in partition_pause.observed(i) if s.pending)
                                            or step == jumbo.observe(True, wait=True)
                                            or plan.name == drain_last.JUMBO and step in (
                                                jumbo.observe(True, wait=True, owner=owners.SHARD),
                                                drain_last.completion())
                                            or "stream.await" in step.rules
                                            and (plan.name.startswith((routed_restart.PREFIX, stream_sharding.PREFIX))
                                                 or plan in shard_streams.paired() or plan == declared_queries.targeted())
                                            and step.command == "getMore" and step.pending == streams.empty_batch(step.request)
                                            or "transfer.active" in step.rules
                                            or type(step) is outage.RestoreData and "outage.restore" in step.rules
                                            or {transfer_restart.SETTLED, transfer_restart.SETTLED_ONE}.intersection(step.rules)
                                            and plan in interrupted_commits()
                                            or {"owners.restart", dedicated.RESTART, "partition.reopen",
                                                transfer_restart.RESTART_ONE}.intersection(step.rules)
                                            and type(step) is owners.DataStep
                                            and step.command == "hello"):
                            raise ValueError("invalid two-shard wait")
                    elif retention.WAITS.intersection(step.rules):
                        if not step.pending or plan != retention.schedule():
                            raise ValueError(f"invalid TTL removal wait in {plan.name}")
                    elif default_admission.WAIT in step.rules:
                        if not wait or plan.profile != replica.ROUTERS or plan.name != default_admission.PAIR:
                            raise ValueError("invalid router settings refresh")
                    elif plan.profile == replica.VOTERS:
                        if not wait or not {"voter.visible", "voter.successor", "voter.rejoin",
                                            "voter.maintenance_state", "voter.sync_status", default_propagation.WAIT,
                                            "quorum.observe", "catchup.metrics", "sync.complete",
                                            "recover.local", "region.advertise", "chain.source",
                                            "chain.advertise", "await.advanced", "split.health"}.intersection(step.rules):
                            raise ValueError(f"invalid follower wait in {plan.name}")
                    elif observed_queries.WAITS.intersection(step.rules) or marked:
                        if not wait or not (marked or plan.profile == replica.SAMPLING) or not step.pending:
                            raise ValueError(f"invalid sampler wait in {plan.name}")
                    elif "force.return" in step.rules:
                        if not wait or not same_pattern(step, tuple(forced_stepdown.elect())[1]):
                            raise ValueError("invalid forced election wait")
                    elif "session.sync" in step.rules:
                        if not wait or plan.profile != replica.STORE or step.pending != session_store.batch([]):
                            raise ValueError(f"invalid session synchronization wait in {plan.name}")
                    elif "expiry.await" in step.rules:
                        if not wait or step != expiry.storage(pending=True) or plan != expiry.observe():
                            raise ValueError(f"invalid image expiry wait in {plan.name}")
                    elif "stream.await" in step.rules:
                        if (not wait or step.command != "getMore" or not step.pending
                                or type(step.request["getMore"]) is not Ref
                                or step.pending != streams.empty_batch(step.request)):
                            raise ValueError(f"invalid stream wait in {plan.name}")
                    elif (not wait or plan.name != replica.SETUPS[plan.profile] or step.command != "hello"
                          or list(handles(step.pending))):
                        raise ValueError(f"invalid primary wait in {plan.name}")
                if silent and step.reopen_before:
                    raise ValueError(f"{plan.name} unobserved silent writes before reopen")
                silent = step.expect is None
                if silent != bool(step.flags & 2) or silent != ("wire.silence" in step.rules):
                    raise ValueError(f"{plan.name} inconsistent acknowledgment flags")
                if silent and (step.review or step.request.get("writeConcern", {}).get("w") != 0):
                    raise ValueError(f"{plan.name} invalid silent request")
            if layer == "client" and step.request["api"] in crypt_commands.CONTEXTS:
                # The full program was checked against its registered inputs above.
                if not qe or step.command or step.expect.fields["events"] or "command" in step.request:
                    raise ValueError("unregistered library context")
            elif layer == "client" and step.request["api"] not in exports:
                raise ValueError(f"unknown C entry point {step.request['api']}")
            if layer == "client":
                drops = driver_events(plan, step, seen_commands, drops)
            if not step.rules:
                raise ValueError(f"step lacks evidence in {plan.name}")
            review = getattr(step, "review", None)
            if review and (review.rule in step.rules or not independent_review(step)):
                raise ValueError(f"source review must be separate and ground in {plan.name}")
            for key in (*step.rules, *((review.rule,) if review else ())):
                rule = rules[key]
                if "witness" in rule:
                    raise ValueError(f"driver-model obligation in a deployment plan {key}")
                if bool(rule.get("sourceReview") or rule.get("publishedAgainst")) != bool(review and review.rule == key):
                    raise ValueError(f"unregistered source review in {plan.name} for {key}")
                if "publishedAgainst" in rule and rule["publishedAgainst"] not in step.rules:
                    raise ValueError(f"missing comparison obligation for {key} in {plan.name}")
                if rule["commands"] and step.command not in rule["commands"]:
                    raise ValueError(f"{plan.name} uses {key} on {step.command}")
                if (rule["layer"] == "client") != (layer == "client"):
                    raise ValueError(f"wrong layer {key}")
                used[key] += 1
            predicate = (collection_choice(step, index, agreements)
                         if layer == "client" and "client.collection_choice" in step.rules else step.expect)
            if layer == "client" and monitored_writes.READ in step.rules:
                predicate = monitored_write_predicate(step)
            if layer == "wire" and "rwatch.last" in step.rules:
                predicate = routed_choice(step, index, agreements)
            if type(step) is internal_info.Identify or "internal.client" in step.rules:
                if (layer != "wire" or plan.profile != "standalone" or step != internal_info.identify()
                        or step.local_endpoint.name in bound):
                    raise ValueError("invalid local socket binding")
                bound[step.local_endpoint.name] = step.local_endpoint.kind
            for term in (*handles(step.request), *handles(predicate, allow_agreement=layer == "wire")):
                if type(term) is Ref:
                    if term.name not in bound:
                        raise ValueError(f"{plan.name} uses unbound handles {term.name}")
                    if term.kind is not None and bound[term.name] != term.kind:
                        raise ValueError(f"{plan.name} uses incompatible type for {term.name}")
                elif term.name in bound:
                    raise ValueError(f"{plan.name} rebinds {term.name}")
                else:
                    bound[term.name] = term.kind
                    if step.command == "usersInfo" and term.kind is Kind.UUID:
                        identities.add(term.name)
        for name, positions in agreements.items():
            i, arity = positions[0]
            if name == declared_transactions.DECISION:
                # The sealed token plans link an in-transaction read to
                # the retry, or a commit to its externally visible state.
                # A probed commit ties all three observations together.
                probe = declared_transactions.PROBE in plan.steps[i].rules
                next_step = plan.steps[i + 1] if i + 1 < len(plan.steps) else None
                count = 3 if probe and next_step and next_step.command == "commitTransaction" else 2
                if (layer != "wire" or not plan.name.startswith(declared_transactions.PREFIX)
                        or positions != [(i + offset, 2) for offset in range(count)]):
                    raise ValueError(f"invalid recovery decision in {plan.name}")
                continue
            if name == migration_fields.AGREEMENT and plan.profile == replica.SHARDS:
                # Only the two frozen concern failures have three correlated
                # observations of catalog ownership and physical placement.
                if (layer != "wire" or positions != [(i + j, 2) for j in range(3)]
                        or any(migration_fields.EFFECT not in s.rules for s in plan.steps[i:i+3])):
                    raise ValueError(f"invalid migration ownership checks in {plan.name}")
                continue
            if name == index_removal.AGREEMENT and plan.profile == replica.SHARDS:
                # The exact two-owner schedule was checked above. Require
                # one choice for the drop, both members and the router.
                if (layer != "wire" or positions != [(i + j, 2) for j in range(4)]
                        or any(index_removal.EFFECT not in step.rules for step in plan.steps[i:i+4])):
                    raise ValueError(f"invalid wildcard catalog checks in {plan.name}")
                continue
            if len(positions) != 2 or positions[1][1] != arity:
                raise ValueError(f"expected paired outcome agreement in {plan.name}")
            gap = plan.steps[i + 1:positions[1][0]]
            if layer == "client":
                if ([s.request["api"] for s in gap] != [collection_bulk.PREFIX + "get_server_id",
                                                        collection_bulk.PREFIX + "destroy"]
                        or any(s.command or s.expect.fields["events"] for s in gap)):
                    raise ValueError(f"unexpected calls between write and readback in {plan.name}")
                continue
            # The observations may straddle one unconditional command. No
            # restart, scheduling dependency or handle can join the pair.
            if len(gap) > 1 or any(
                    type(s.expect) is not Contains or s.review or s.pending or s.reopen_before
                    or s.flags or s.start_before or s.on_member or list(handles((s.request, s.expect))) for s in gap):
                raise ValueError(f"invalid intervening command in {plan.name}")
        if silent:
            raise ValueError(f"{plan.name} no response after silent request")
    expected = {key for key, r in rules.items() if "witness" not in r
                and (r["layer"] == "client") == (layer == "client")}
    if expected - used.keys():
        raise ValueError(f"rules without histories {sorted(expected - used.keys())}")
    return used


DRIVER_SUITES = {"insert_many": (client_batches, {"insert"}), "exhaust": (client_exhaust, {"find", "getMore"}),
                 "api": (api_peer, {"hello", "ping"}),
                 "metadata": (client_metadata, {"hello", "ping"}),
                 handshake_mechanisms.SUITE: (handshake_mechanisms, {"hello", "ping"}),
                 "visibility": (private_events, {"authenticate", "createUser", "updateUser", "hello"}),
                 "log-redaction": (private_logs, {"authenticate", "createUser", "updateUser", "hello"}),
                 "selection-outage": (selection_outage, {"hello", "insert", "bulkWrite"}),
                 "heartbeat-outage": (heartbeat_outage, {"hello"}),
                 "concern-events": (monitored_concern, {"insert", "endSessions"}),
                 "implicit-reads": (implicit_reads, {"find", "endSessions"}),
                 "retry-clocks": (retry_clocks, {"find", "endSessions"}),
                 session_isolation.SUITE: (session_isolation, {"find", "endSessions"}),
                 idle_connection.SUITE: (idle_connection, {"find", "ping", "hello"}),
                 stream_fallback.SUITE: (stream_fallback, {"aggregate", "find", "getMore",
                                                           "killCursors", "endSessions"}),
                 retry_selection.SUITE: (retry_selection, set(retry_selection.METHODS)),
                 "count": (estimated, {"count"}),
                 "bulk-errors": (bulk_failures, {"bulkWrite"}),
                 bulk_cleanup.SUITE: (bulk_cleanup, {"bulkWrite", "getMore", "killCursors"}),
                 "write-errors": (retry_errors, {"insert", "delete", "update", "findAndModify", "endSessions"}),
                 "error-api": (client_errors, {"insert"}),
                 "grid-removal": (grid_removal, {"listIndexes", "createIndexes", "find", "delete"}),
                 "index-pages": (index_controls, {"listIndexes", "getMore"}),
                 "session-sweep": (session_sweep, {"ping", "endSessions"}),
                 "grid-status": (grid_streams, {"listIndexes", "createIndexes", "find"}),
                 "grid-write": (grid_partial, {"find"}),
                 "grid-reject": (grid_rejection, {"find", "insert", "delete"}),
                 "silent-hints": (silent_hints, {"update", "delete", "findAndModify"}),
                 "commit": (client_commit, {"insert", "commitTransaction", "endSessions"})}


LOCAL_SUITES = (driver_runtime.SUITE, log_settings.SUITE, uri_parser.SUITE, uri_release.SUITE,
                uri_controls.SUITE, uri_settings.SUITE, uri_prose.SUITE, uri_disclosure.SUITE, uri_typed.SUITE,
                dns_txt.SUITE, dns_srv.SUITE, public_suffix.SUITE, dns_seeds.SUITE, dns_seeds.ORDER, dns_poll.SUITE,
                dns_public.SUITE,
                socket_calls.SUITE, tls_streams.SUITE, bson_time.SUITE, vector_views.SUITE,
                bson_prose.SUITE, bson_corpus.SUITE, library.SUITE)


@cache
def local_cases():
    zone = {r["owner"]: r["answers"] for r in sources.rows("dns_zone")}
    return {driver_runtime.SUITE: [driver_runtime.program(sources.C_DRIVER["version"])],
            library.SUITE: [*library.histories(), *server_choice.histories(sources.rows("selection_fixtures")),
                            *description_times.histories(),
                            *discovery_phases.histories(sources.rows("discovery_fixtures")),
                            *discovery_roles.histories(sources.rows("discovery_fixtures"))],
            bson_time.SUITE: bson_time.histories(sources.rows("oid_times")),
            vector_views.SUITE: vector_views.histories(sources.rows("bson_vectors")),
            bson_prose.SUITE: [*bson_prose.histories(), *dbrefs.validations(sources.rows("dbref_validation")),
                               *uuid_binary.local(), *decimal_inputs.local(sources.rows("bson_corpus"))],
            bson_corpus.SUITE: bson_corpus.histories(sources.rows("bson_corpus")),
            log_settings.SUITE: log_settings.histories(),
            uri_parser.SUITE: uri_parser.histories(sources.rows("uri_cases")),
            uri_release.SUITE: uri_release.histories(sources.rows("uri_cases")),
            uri_controls.SUITE: uri_controls.histories(sources.rows("uri_cases")),
            uri_settings.SUITE: [*uri_settings.histories(sources.rows("uri_option_types")),
                                 *uri_constraints.histories(), *uri_literals.histories(),
                                 *uri_mechanisms.histories()],
            uri_prose.SUITE: uri_prose.histories(),
            uri_disclosure.SUITE: uri_disclosure.registered(sources.rows("uri_disclosure")),
            uri_typed.SUITE: uri_typed.histories(sources.rows("uri_typed")),
            dns_txt.SUITE: dns_txt.histories(),
            dns_srv.SUITE: dns_srv.histories(sources.rows("srv_hosts")),
            public_suffix.SUITE: public_suffix.histories(sources.rows("suffix_examples")),
            dns_seeds.SUITE: dns_seeds.histories(sources.rows("dns_examples"), zone),
            dns_seeds.ORDER: dns_seeds.order(sources.rows("dns_examples"), zone),
            dns_poll.SUITE: dns_poll.histories(sources.rows("dns_polling"), zone),
            dns_public.SUITE: dns_public.histories(sources.rows("dns_public"), zone),
            socket_calls.SUITE: socket_calls.histories(), tls_streams.SUITE: tls_streams.histories()}


def local_inventory(rules):
    exports = {name for h in sources.rows("client") if h["via"] is not None for name in h["exports"]}
    bson_apis = {suite: {row["name"] for row in sources.rows(key)} for suite, key in (
        (bson_time.SUITE, "bson_time"), (vector_views.SUITE, "bson_vector_api"),
        (bson_prose.SUITE, "bson_prose_api"), (bson_corpus.SUITE, "bson_corpus_api"))}
    bson_exports = set().union(*bson_apis.values())
    active = set()
    names = set()
    groups = {}
    for suite, programs in local_cases().items():
        calls = Counter()
        api_names = bson_apis.get(suite, exports)
        for program in programs:
            if program.name in names or program.profile != uri_parser.PROFILE or not program.steps:
                raise ValueError("invalid local program identity")
            names.add(program.name)
            for step in program.steps:
                api = step.request["api"]
                if api not in api_names or step.command is not None or step.expect.fields["events"] != [] or not step.rules:
                    raise ValueError("invalid local driver call")
                calls[api] += 1
                active.update(step.rules)
        if suite in bson_apis and set(calls) != api_names:
            raise ValueError(f"{suite} declarations and calls differ")
        groups[suite] = {"cases": len(programs), "calls": dict(sorted(calls.items()))}
    if active != {key for key, r in rules.items() if r.get("witness") == uri_parser.PROFILE}:
        raise ValueError("local driver rules and programs disagree")
    return {"suites": groups, "rules": sorted(active), "libbson": sorted(bson_exports),
            "uriSkips": [{k: r[k] for k in ("suite", "index", "skip")} for r in sources.rows("uri_cases") if r["skip"]],
            "mandatoryReviews": {k: rules[k]["mandatoryReview"] for k in sorted(active)
                                 if "mandatoryReview" in rules[k]}}


def driver_cases(rules):
    """Synthetic peer calls are never counted as deployed behavior."""
    exports = {name for h in sources.rows("client") if h["via"] is not None for name in h["exports"]}
    cases, entries = {}, {}
    for suite, (model, commands) in DRIVER_SUITES.items():
        apis = model.APIS if hasattr(model, "APIS") else (model.API,)
        if not apis or set(apis) - exports:
            raise ValueError("missing driver-model entry point")
        entries[suite] = {"api": ", ".join(apis), "cases": [case.name for case in model.CASES]}
        for case in model.CASES:
            if case.name in cases or not case.rules:
                raise ValueError("missing or duplicate driver-model case")
            cases[case.name] = case.rules
            for key in case.rules:
                rule = rules.get(key, {})
                if (rule.get("layer") != "client" or not rule["commands"]
                        or not commands.issuperset(rule["commands"])):
                    raise ValueError(f"wrong driver model rule {key}")
    active = {key for ids in cases.values() for key in ids}
    if active != {key for key, rule in rules.items() if rule.get("witness") == "driver-model"}:
        raise ValueError("driver-model case and registry disagree")
    return {"cases": cases, "rules": sorted(active), "suites": entries,
            "mandatoryReviews": {k: rules[k]["mandatoryReview"] for k in sorted(active)
                                 if "mandatoryReview" in rules[k]}}


def isolated():
    permitted = {"copy", "dataclasses", "enum", "itertools", "math", "typing"}
    for path in sorted(sources.SPEC.glob("mongo80/*.py")):
        for node in ast.walk(ast.parse(path.read_text())):
            if isinstance(node, ast.Import):
                modules = {a.name for a in node.names}
            elif isinstance(node, ast.ImportFrom) and not node.level:
                if path.name == "vector_views.py" and node.module == "struct" and [a.name for a in node.names] == ["unpack"]:
                    continue
                if (path.name == "numeric_order.py" and node.module == "decimal"
                        and [a.name for a in node.names] == ["Decimal"]):
                    continue
                if (path.name == "conversions.py" and node.module == "decimal"
                        and [a.name for a in node.names] == ["Decimal", "Inexact", "Underflow"]):
                    continue
                if (path.name == "numeric.py" and node.module == "decimal"
                        and [a.name for a in node.names] == ["Decimal", "ROUND_CEILING", "ROUND_DOWN", "ROUND_FLOOR"]):
                    continue
                if path.name == "arithmetic.py" and (node.module, [a.name for a in node.names]) in (
                        ("decimal", ["Context", "Decimal", "ROUND_HALF_EVEN"]),
                        ("operator", ["add", "mul", "sub"])):
                    continue
                if node.module == "ipaddress" and [a.name for a in node.names] == ["IPv4Address", "IPv4Network"]:
                    continue
                if node.module == "datetime" and [a.name for a in node.names] == ["datetime", "timezone"]:
                    continue
                if node.module == "json" and [alias.name for alias in node.names] == ["loads"]:
                    continue
                if (path.name == "extended_json.py" and node.module == "json"
                        and [alias.name for alias in node.names] == ["dumps"]):
                    continue
                if node.module == "base64" and [alias.name for alias in node.names] in (
                        ["b64decode"], ["b64encode"], ["b64decode", "b64encode"]):
                    continue
                if (path.name == "query_telemetry.py" and node.module == "hmac"
                        and [alias.name for alias in node.names] == ["digest"]):
                    continue
                if (path.name in ("sessions.py", "session_access.py") and node.module == "hashlib"
                        and [alias.name for alias in node.names] == ["sha256"]):
                    continue
                modules = {node.module}
            elif isinstance(node, ast.Attribute) and node.attr in ("now", "utcnow", "today"):
                raise ValueError(f"external clock in {path.name}")
            elif isinstance(node, ast.Name) and node.id in ("open", "__import__", "exec", "eval"):
                raise ValueError(f"external input or dynamic code in {path.name}")
            else:
                continue
            if modules - permitted:
                raise ValueError(f"external dependency in {path.name} {modules - permitted}")


def unshards(plan):
    """A successful key removal can wait for the entire replacement to finish."""
    return any(s.command == "unshardCollection" and
               {"client.unshard", "reshape.single", recipient_option_pairs.CLIENT}.intersection(s.rules)
               for s in plan.steps)


def test_control_programs(rules):
    plans = list(fail_points.histories())
    active = set()
    for plan in plans:
        default = plan.name == "failpoint_default"
        if plan.profile != ("standalone" if default else fail_points.PROFILE):
            raise ValueError("invalid server test profile")
        for step in plan.steps:
            if type(step) is not fail_points.Probe or step.rules[:2] != ("wire.frame", "wire.body"):
                raise ValueError("unexpected server test operation")
            if len(step.rules) < 3 or (default and step.command == fail_points.CONFIGURE and
                                       step.expect != fail_points.fail(59)):
                raise ValueError("missing test command guard")
            for key in step.rules[2:]:
                if rules[key].get("witness") != fail_points.SUITE or step.command not in rules[key]["commands"]:
                    raise ValueError(f"unregistered server test rule {key} on {step.command}")
                active.add(key)
    if active != {k for k, r in rules.items() if r.get("witness") == fail_points.SUITE}:
        raise ValueError("unwitnessed server test rule")
    return plans


def native_programs(rules, rows, model=server_faults):
    import native_links
    registry = {server_faults: native_links.registered, server_routers: native_links.routers,
                server_discovery: native_links.discovery}
    programs = registry[model]()
    links = [(r["suite"], r["testIndex"]) for r in rows if "serverFault" in r and native_links.family(r) is model]
    if len(links) != len(programs) or set(links) != programs.keys():
        raise ValueError("unmatched published server control")
    result = [] if model is server_discovery else [model.bootstrap()]
    result.extend({p.name: p for p in programs.values()}.values())
    if model is server_faults:
        # Independent controls supply no credit for a published unified test.
        result.extend(maintenance.controlled())
        result.extend(bulk_faults.histories())
        result.append(insert_details.native())
        result.extend(stream_recovery.histories())
        result.extend(retry_sequences.histories())
        result.extend(server_retry_clocks.histories())
        result.extend(retry_members.histories())
        result.extend(adaptive_retries.histories())
        result.extend(transaction_backoff.histories())
        result.extend(transaction_timeout.histories())
    elif model is server_routers:
        result.extend(stream_router_faults.histories())
        result.extend(router_retries.histories())
    elif model is server_discovery:
        result.extend(retry_pool.histories())
    active = set()
    for program in result:
        for step in program.steps:
            review = getattr(step, "review", None)
            for key in (*step.rules, *((review.rule,) if review else ())):
                rule = rules[key]
                if rule.get("publishedAgainst"):
                    if (model is not server_faults or review is None or review.rule != key
                            or rule["publishedAgainst"] not in step.rules or rule.get("witness") != model.SUITE):
                        raise ValueError("unbound native comparison " + key)
                elif review and review.rule == key:
                    raise ValueError("unregistered native comparison " + key)
                if "witness" not in rule:
                    continue
                if rule["witness"] != model.SUITE or (rule["commands"] and step.command not in rule["commands"]):
                    raise ValueError("unregistered native control rule " + key)
                active.add(key)
    if active != {k for k, r in rules.items() if r.get("witness") == model.SUITE}:
        raise ValueError("unwitnessed native control rule")
    return result


def pool_programs(rules, suite="pool-events"):
    from mongo80 import pool_supplement
    programs = (pool_faults.histories() if suite == pool_faults.SUITE
                else pool_events.histories() + pool_supplement.histories())
    return public_programs(rules, suite, programs)


def monitoring_programs():
    return [*auth_monitor.histories(), *timeout_auth.histories()]


def helper_programs():
    return [*driver_helpers.histories(), vector_helpers.program(sources.rows("bson_vectors")),
            *cmap_scripts.histories(sources.rows("cmap_scripts")),
            *handshake_helpers.histories(), *metadata_updates.histories(sources.rows("handshake_updates")),
            *plain_validation.histories(), server_choice.window_program(sources.rows("selection_fixtures"))]


def public_programs(rules, suite, programs):
    active = set()
    for program in programs:
        step, = program.steps
        review = getattr(step, "review", None)
        if review and (suite != driver_helpers.SUITE or type(step) is not ComparedCall
                       or review.rule in step.rules or not independent_review(step)
                       or rules[review.rule].get("publishedAgainst") not in step.rules):
            raise ValueError("unbound supplemental driver comparison")
        for key in (*step.rules, *((review.rule,) if review else ())):
            if bool(rules[key].get("publishedAgainst")) != bool(review and review.rule == key):
                raise ValueError("unregistered supplemental driver comparison " + key)
            if rules[key].get("witness") != suite or step.command not in rules[key]["commands"]:
                raise ValueError("unregistered supplemental driver rule " + key)
            active.add(key)
    if active != {k for k, r in rules.items() if r.get("witness") == suite}:
        raise ValueError("unwitnessed supplemental driver rule")
    return programs


def long_replacement(plan):
    if any(dedicated_auto.WAIT in s.rules for s in plan.steps):
        return (any("dedicated.complete" in s.rules for s in plan.steps)
                and not any(dedicated_auto.CLOCK in s.rules for s in plan.steps))
    return unshards(plan) or any({"reshape.clock", "transfer.clock", "client.transfer",
                                  recipient_option_pairs.CLIENT}.intersection(s.rules)
                                 for s in plan.steps)


@cache
@defer_cycle_scans()
def _suites():
    import obligations
    import reply_observations
    import runner_skips
    sources.verify_inventory()
    programs = sources.rows("unified")
    obligations.summarize(programs, sources.rows("assertions"))
    runner_skips.summarize(programs, sources.rows("runner_skips"))
    isolated()
    rules = rulebook()
    peers = driver_cases(rules)["cases"]
    local_inventory(rules)
    for (name, line, _, _), (_, key) in ledger.fields.REFINEMENTS.items():
        if name not in rules[key]["commands"] or not any(
                citation.startswith(f"manual/reference/command/{name}.txt#L{line}-")
                for citation in rules[key]["evidence"]):
            raise ValueError(f"uncited field type refinement {key}")
    catalog = catalog_histories()
    drop_local = list(index_removal.standalone())
    catalog.extend(drop_local)
    schema_wire = list(schema_cases.histories())
    schema_restart = schema_cases.lifecycle(reopen=True)
    catalog.extend(schema_wire)
    text_wire = list(fulltext_cases.histories())
    text_restart = fulltext_cases.lifecycle(reopen=True)
    catalog.extend(text_wire)
    mapreduce_wire = list(map_reduce.histories())
    mapreduce_restart = map_reduce.write("reduce", recovery=True)
    catalog.extend(mapreduce_wire)
    proximity_wire = list(geo_near_cases.histories())
    proximity_restart = geo_near_cases.recovery()
    catalog.extend(proximity_wire)
    regions_wire = list(geo_cases.histories())
    regions_restart = geo_cases.sphere(True)
    catalog.extend(regions_wire)
    index_cases = [*catalog_options.pages(), catalog_options.hidden(), catalog_options.visibility()]
    create_quorum = catalog_options.quorum()
    index_reopen = catalog_options.hidden(reopen=True)
    catalog.extend(index_cases)
    write_paths = list(write_path_cases.histories())
    catalog.extend(write_paths)
    filtered = list(index_conditions.histories())
    index_restarts = [index_conditions.partial(reopen=True), index_conditions.ttl(reopen=True)]
    catalog.extend(filtered)
    caches = list(plan_cache.histories())
    cache_reopen = plan_cache.lifecycle("restart", reopen=True)
    catalog.extend(caches)
    views = list(view_cases.histories())
    view_reopen = view_cases.lifecycle(reopen=True)
    catalog.extend(views)
    capped_wire = list(capped.histories())
    tail_wire = list(tail.histories())
    capped_wire.extend(tail_wire)
    capped_reopen = capped.recovery()
    catalog.extend(capped_wire)
    bulk = list(bulk_histories())
    bulk_options = list(bulk_model.option_histories())
    bulk.extend(bulk_options)
    upsert_batches = [*bulk_upserts.histories(), *null_upserts.histories(False)]
    bulk.extend(upsert_batches)
    failed_bulks = list(bulk_failures.wire())
    bulk.extend(failed_bulks)
    aggregate = list(aggregate_histories())
    facets = list(facet_cases.histories())
    aggregate.extend(facets)
    buckets = list(bucket_cases.histories())
    aggregate.extend(buckets)
    array_exprs = [*array_cases.histories(), *array_cases.set_histories()]
    aggregate.extend(array_exprs)
    focused = {key: list(module.histories()) for key, module in AGGREGATE_FAMILIES.items()}
    for raw in focused.values():
        aggregate.extend(raw)
    bit_expressions = list(bit_cases.expressions())
    aggregate.extend(bit_expressions)
    window_stages = list(window_cases.histories())
    aggregate.extend(window_stages)
    joins = list(join_cases.histories())
    aggregate.extend(joins)
    outputs = list(output.histories())
    merged = list(merge_cases.histories())
    outputs.extend(merged)
    aggregate.extend(outputs)
    output_reopen = output.recovery()
    stable_list = sources.rows("stable")
    stable = list(stable_histories(stable_list))
    continuations = list(api_continuations.histories(stable_list))
    strict_commands = [api_continuations.strict_catalog(stable_list), api_continuations.strict_sessions()]
    concern = [*concerns.writes(), *concerns.reads()]
    concern_options_wire = list(concern_options.histories())
    named_wire = list(named_concerns.histories())
    routed_modes = list(routed_concerns.histories())
    concern_rejections_wire = list(concern_rejections.histories())
    session_wire = list(sessions.histories())
    store_wire = [session_store.bootstrap(), session_store.synced(), *session_store.unknowns(),
                  *(p for p in session_wire if p.profile == replica.STORE)]
    store_limits = list(session_store.restrictions())
    store_restart = session_store.synced(True)
    catalog_wire = list(transaction_catalog.histories())
    txn = [*transactions.histories(), *catalog_wire]
    retry_wire = list(retry.histories())
    snapshot_wire = list(snapshot.histories())
    causal_wire = list(causal.histories())
    events = [*streams.histories(), *stream_catalog.histories(), *stream_transaction.histories(),
              *stream_images.histories(), *stream_expanded.histories()]
    expiration = list(expiry.histories())
    split_wire = list(stream_split.histories())
    events.extend(split_wire)
    events.extend(expiration)
    restarts = list(stream_restart.histories())
    events.extend(restarts)
    cross_db = list(cross_rename.histories())
    events.extend(cross_db)
    rs = [replica.bootstrap(), *(p for p in session_wire if p.profile == "replica"),
          *txn, *retry_wire, *snapshot_wire, *causal_wire, *events]
    sample_transactions = list(sample_plans.histories())
    rs.extend(sample_transactions)
    quorum_wire = list(index_quorum.histories())
    rs.extend(quorum_wire)
    output_levels = list(merge_cases.concern_histories())
    rs.extend(output_levels)
    search_wire = list(search_indexes.histories())
    rs.extend(search_wire)
    hosted_wire = list(search_indexes.stage_histories())
    rs.extend(hosted_wire)
    cluster_replica = [cluster_catalog.ordinary(), cluster_catalog.view(), *cluster_catalog.invalid()]
    rs.extend(cluster_replica)
    analyzer_wire = list(query_analyzer.histories())
    rs.extend(h for h in analyzer_wire if h.profile == "replica")
    rs.extend(store_limits)
    rs.append(create_quorum)
    global_defaults = list(defaults.histories())
    rs.extend(global_defaults)
    default_restart = default_propagation.recovery()
    rs.append(default_restart)
    default_errors = default_admission.invalid()
    rs.append(default_errors)
    members = list(topology.histories())
    replica_controls = monitored_replica.history(driver=False)
    members.append(replica_controls)
    forced = forced_stepdown.histories()
    reconfig_wire = list(secondary_reconfiguration.histories(driver=False))
    rs.extend(reconfig_wire)
    rs.extend(members)
    log_admin = list(oplog.histories())
    rs.extend(log_admin)
    log_restarts = [oplog.recovery(), oplog.recovery(flush=True), *oplog.orderly()]
    blocks = list(write_block.histories())
    rs.extend(blocks)
    parameters = list(cluster_parameters.histories())
    rs.extend(parameters)
    deadlines = list(read_limits.histories())
    rs.extend(deadlines)
    empty_changes = date_cases.empty()
    rs.append(empty_changes)
    session_context_wire = list(session_context.histories())
    rs.extend(session_context_wire)
    encrypted_crud_wire = list(encrypted_crud.histories())
    rs.extend(encrypted_crud_wire)
    encrypted_catalog_wire = list(encrypted_catalog.histories())
    rs.extend(encrypted_catalog_wire)
    oplog_replay_wire = list(oplog_replay.histories())
    rs.extend(oplog_replay_wire)
    parameter_restart = cluster_parameters.recovery()
    parameter_local = list(cluster_parameters.standalones())
    shapes = list(query_settings.histories())
    rs.extend(shapes)
    shape_local = query_settings.unsupported()
    shape_restart = query_settings.recovery()
    diagnostic = [*diagnostics.histories(), *diagnostics.invalid(), *statistics.histories(),
                  *range_size.histories(), *database_hash.histories(), *usage.histories()]
    explained = list(explain.histories())
    diagnostic.extend(explained)
    meta = [metadata.inventory(), metadata.oversized(), *metadata.restrictions()]
    diagnostic.extend(meta)
    runtime = [*settings.histories(), *logging.histories(), configured.selections(), configured.startup(False)]
    profiler = list(profiling.histories())
    runtime.extend(profiler)
    option_suites = {m.SUITE: list(m.histories(driver=False)) for m in OPTION_TYPES.values()}
    option_suites.update({m.SUITE: list(m.histories(driver=False)) for m in API_OPTIONS})
    topology_options = {replica.ROUTER: [], replica.SHARDS: [], replica.VOTERS: []}
    for group in option_suites.values():
        for p in group:
            # Register each profile only after its bootstrap.
            topology_options.get(p.profile, runtime).append(p)
    resets = [*settings.recovery(), configured.startup(True)]
    find_wire = [*find_cases.histories(), *limit_cases.histories()]
    projections = list(projection_cases.histories())
    find_wire.extend(projections)
    bit_filters = list(bit_cases.queries())
    find_wire.extend(bit_filters)
    crud_wire = list(crud_cases.histories())
    argument_wire = [*crud_writes.wire_sort(), *crud_bulk.wire()]
    crud_wire.extend(argument_wire)
    dated = list(date_cases.histories())
    crud_wire.extend(dated)
    collated = [*collation_cases.histories(), *collated_sets.histories(), *collated_projections.programs(False)]
    numeric_runs = list(collation_runs.histories(driver=False))
    collated.extend(numeric_runs)
    linguistic = list(linguistic_cases.histories(driver=False))
    collated.extend(linguistic)
    locales = list(collation_catalog.histories(driver=False))
    collated.extend(locales)
    collation_reopen = collation_cases.recovery()
    catalog.extend(collated)
    plans = histories() + find_wire + catalog + bulk + aggregate + stable + concern + diagnostic + rs + runtime
    collision, = sources.rows("merge_collision")
    collision_wire = write_responses.wire(collision)
    plans.append(collision_wire)
    plans.extend(crud_wire)
    script_wire = list(scripting_cases.histories())
    plans.extend(script_wire)
    stats_wire = list(query_stats.histories())
    plans.extend(stats_wire)
    disabled_wire = list(scripting_cases.disabled())
    plans.extend(disabled_wire)
    plans.append(shape_local)
    plans.extend(parameter_local)
    roles = list(role_cases.histories())
    plans.extend(roles)
    builtin = list(builtin_roles.histories())
    plans.extend(builtin)
    qualified_wire = qualified_roles.Scenario(False).finish()
    plans.append(qualified_wire)
    role_restart = role_cases.permissions(reopen=True)
    users = list(user_cases.histories())
    plans.extend(users)
    encrypted = [secure.handshake()]
    plans.extend(encrypted)
    access_setup = [replica.secure_bootstrap()]
    plans.extend(access_setup)
    plans.extend(store_wire)
    propagated = default_propagation.propagation()
    voter_wire = [*voters.wire(), propagated]
    plans.extend(voter_wire)
    session_router_init = session_preference.bootstrap()
    plans.append(session_router_init)
    plans.extend(topology_options[replica.VOTERS])
    plans.extend(forced)
    replica_options_wire = [replica_options.exercise(), replica_options.quorum(), replica_options.compact()]
    plans.extend(replica_options_wire)
    building = live_quorum.histories()
    plans.extend(building)
    build_progress = index_progress.history()
    plans.append(build_progress)
    explicit_samples = sample_markers.cases()
    sample_data = [observed_queries.bootstrap(), observed_queries.observe(), observed_queries.observe(True)]
    plans.extend(sample_data)
    sample_edges = [sample_markers.unsupported(), sample_markers.bulk_write(), *sample_markers.original_cases()]
    sample_edges.extend(sample_markers.malformed(op, flag) for op in ("insert", "bulkWrite")
                        for flag in (sample_markers.QUERY, sample_markers.COLLATION))
    barriers = list(locks.histories())
    plans.extend(barriers)
    interruptions = [interrupt.interrupted()]
    plans.extend(interruptions)
    routed = [*routing.standalone(), routing.bootstrap(), *routing.histories()]
    placement = list(placement_cases.histories())
    plans.extend(routed)
    plans.extend(topology_options[replica.ROUTER])
    constraints = list(operator_trials.histories())
    distinct_rows = sources.rows("distinct_cases")
    distinct_wire = list(distinct_cases.histories(distinct_rows, driver=False))
    plans.extend(distinct_wire)
    cover_wire = list(covered_paths.histories(driver=False))
    plans.extend(cover_wire)
    tuple_wire = list(compound_unique.histories(driver=False))
    plans.extend(tuple_wire)
    element_rows = sources.rows("element_cases")
    element_wire = list(element_cases.histories(element_rows, driver=False))
    plans.extend(element_wire)
    calendar_wire = list(calendar_grids.histories(driver=False))
    plans.extend(calendar_wire)
    plans.extend(constraints)
    rs.extend(h for h in constraints if h.profile == "replica")
    routed.extend(h for h in constraints if h.profile == replica.ROUTER)
    plans.extend(explicit_samples)
    plans.extend(sample_edges)
    router_transactions = list(routed_txn.histories())
    plans.extend(router_transactions)
    plans.append(routed_txn.bootstrap())
    router_recovery = list(routed_txn.recoveries())
    plans.extend(router_recovery)
    maintenance_wire = list(maintenance.histories())
    plans.extend(maintenance_wire)
    plans.extend(placement)
    routed_series = list(series_routing.histories())
    plans.extend(routed_series)
    cluster_routed = [cluster_catalog.routed("wire"), cluster_catalog.balancing()]
    plans.extend(cluster_routed)
    plans.extend(h for h in analyzer_wire if h.profile != "replica")
    ranges = list(range_cases.histories())
    plans.extend(ranges)
    refinement_wire = list(refinement.histories())
    plans.extend(refinement_wire)
    redistribution_wire = list(redistribution.histories())
    plans.extend(redistribution_wire)
    routing_admin_wire = list(routing_admin.histories())
    plans.extend(routing_admin_wire)
    decimal_wire = decimal_cases.roundtrip()
    plans.append(decimal_wire)
    decimal_raw_inputs, decimal_client_inputs = decimal_inputs.histories(sources.rows("bson_corpus"))
    plans.extend(decimal_raw_inputs)
    grid_vectors = sources.rows("gridfs")
    concern_rejections_wire.append(concern_rejections.paired(
        gridfs.explicit(grid_vectors, "grid_wc_read"), "filemd5"))
    legacy_file = gridfs.explicit(grid_vectors)
    file_errors = gridfs.invalid_chunks(grid_vectors)
    plans.extend((legacy_file, file_errors))
    admin_actions = list(node_admin.histories())
    plans.extend(admin_actions)
    rotations = rotation.histories()
    plans.extend(rotations)
    rotation_diagnostics = rotation.diagnostics()
    plans.extend(rotation_diagnostics)
    raw_rotations = list(rotation_bson.histories())
    plans.extend(raw_rotations)
    reloads = certificates.histories()
    plans.extend(reloads)
    shutdowns = lifecycle.histories()
    plans.extend(shutdowns)
    audits = [audit.configuration(), audit.community(), audit.no_role()]
    plans.extend(audits)
    series = [*measurements.histories(), *series_changes.histories()]
    plans.extend(series)
    clustered_wire = list(clustered.histories(sources.rows("clustered_dates")))
    plans.extend(clustered_wire)
    product_example, = sources.rows("wildcard_products")
    wildcard_wire = list(wildcards.histories(product_example))
    plans.extend(wildcard_wire)
    owners_wire = owners.histories()
    plans.extend(owners_wire)
    plans.extend(topology_options[replica.SHARDS])
    final_chunks = drain_last.histories()
    plans.extend(final_chunks)
    default_endpoints = [default_admission.standalone(), default_admission.shards(), default_admission.refresh()]
    plans.extend(default_endpoints)
    plans.extend(concern_options_wire)
    plans.extend(named_wire)
    plans.extend(routed_modes)
    read_concern_wire = list(read_admission.histories())
    plans.extend(read_concern_wire)
    applied_wire = list(applied_defaults.histories())
    plans.extend(applied_wire)
    allowed = {row["symbol"] for row in stable_list if row["role"] == "dbcommand" and row["v1"]}
    concern_rejections_wire = [api_continuations.paired(p, allowed) for p in concern_rejections_wire]
    plans.extend(concern_rejections_wire)
    plans.extend(continuations)
    plans.extend(strict_commands)
    conversions = dedicated.histories()
    plans.extend(conversions)
    loaded = dedicated_load.histories()
    plans.extend(loaded)
    draining = dedicated_ranges.histories()
    plans.extend(draining)
    evacuated = dedicated_auto.histories()
    plans.extend(evacuated)
    first_writes = dedicated_writes.histories()
    plans.extend(first_writes)
    jumbo_wire = [*jumbo.histories(), *jumbo.mixed()]
    plans.extend(jumbo_wire)
    two_routers = transfer_handoff.bootstrap()
    plans.append(two_routers)
    prospective = shard_admission.histories()
    plans.extend(prospective)
    shard_txn_wire = shard_transactions.histories()
    plans.extend(shard_txn_wire)
    shard_counters = shard_statistics.histories()
    plans.extend(shard_counters)
    enlisted = participant_lookup.histories()
    plans.extend(enlisted)
    rank_merges = shard_quantiles.histories()
    plans.extend(rank_merges)
    merged_draws = shard_samples.history()
    plans.append(merged_draws)
    moves = [collection_move.move(cancel=True), collection_move.move()]
    plans.extend(moves)
    admission_wire = list(admission.histories())
    plans.extend(admission_wire)
    operational_wire = list(operational_options.histories())
    plans.extend(operational_wire)
    api_exclusion_wire = list(api_exclusions.histories(sources.rows("commands"), stable_list,
                                                      sources.rows("declarations")))
    plans.extend(api_exclusion_wire)
    reply_fields = result_cases.histories()
    plans.extend(reply_fields)
    split_owners = partitions.histories()
    plans.extend(split_owners)
    index_diagnostics = metadata_indexes.histories()
    plans.extend(index_diagnostics)
    mixed = partition_batches.histories()
    plans.extend(mixed)
    growth = partition_growth.histories()
    plans.extend(growth)
    successive_moves = partition_moves.histories()
    plans.extend(successive_moves)
    ownership_stats = partition_distribution.histories()
    plans.extend(ownership_stats)
    last_ranges = partition_drain.histories()
    plans.extend(last_ranges)
    paused_ranges = partition_pause.histories()
    plans.extend(paused_ranges)
    manual_ranges = partition_cleanup.histories()
    plans.extend(manual_ranges)
    manual_admission = partition_admission.histories()
    plans.extend(manual_admission)
    indexed_ranges = partition_indexes.histories()
    plans.extend(indexed_ranges)
    routed_indexes = owner_indexes.histories()
    plans.extend(routed_indexes)
    drop_routed = index_removal.histories()
    plans.extend(drop_routed)
    cleanup_routed = index_cleanup.histories()
    plans.extend(cleanup_routed)
    index_losses = index_outage.histories(restore=False)
    plans.extend(index_losses)
    routed_atomic = partition_atomic.history()
    plans.append(routed_atomic)
    distributed_reads = partition_reduce.history()
    plans.append(distributed_reads)
    intervals = interval_moves.histories()
    plans.extend(intervals)
    loss = outage.loss()
    plans.append(loss)
    cursor_losses = cursor_outage.histories()
    plans.extend(cursor_losses)
    exhaust_wire = exhaust.histories()
    plans.extend(exhaust_wire)
    boundaries_wire = boundaries.histories()
    plans.extend(boundaries_wire)
    descriptions_wire = list(descriptions.histories())
    plans.extend(descriptions_wire)
    legacy_handshake_wire = list(legacy_hello.histories())
    plans.extend(legacy_handshake_wire)
    balance_probes = list(ordinary_connection.probes())
    plans.extend(balance_probes)
    compression_wire = list(wire_compression.histories())
    plans.extend(compression_wire)
    codec_wire = list(wire_compression.extended())
    plans.extend(codec_wire)
    status_options_wire = [status_options.plan(False), status_options.plan(True)]
    plans.extend(status_options_wire)
    identity_options_wire = [identity_options.secure(), identity_options.transactions()]
    plans.extend(identity_options_wire)
    directory_wire = list(command_directory.histories())
    plans.extend(directory_wire)
    vector_rows = sources.rows("bson_vectors")
    vector_wire = bson_vectors.history(vector_rows)
    plans.append(vector_wire)
    corpus_wire, corpus_clients = corpus_storage.histories(sources.rows("bson_corpus"))
    plans.extend(corpus_wire)
    index_conversion_wire = index_conversion.histories()
    plans.extend(index_conversion_wire)
    restricted_admin_wire = [restricted_admin.anonymous(), restricted_admin.malformed()]
    identity_wire = collection_guards.histories()
    numbered_wire = collection_guards.statement_histories()
    plans.extend(identity_wire)
    plans.extend(numbered_wire)
    plans.extend(restricted_admin_wire)
    forwarded_options_wire = list(forwarded_options.histories())
    plans.extend(forwarded_options_wire)
    search_service_wire = list(search_service.histories())
    plans.extend(search_service_wire)
    query_telemetry_wire = list(query_telemetry.histories())
    plans.extend(query_telemetry_wire)
    index_forms_wire = list(index_forms.histories())
    plans.extend(index_forms_wire)
    routed_metadata = metadata.routed()
    plans.append(routed_metadata)
    snapshot_cursors_wire = list(snapshot_cursors.histories())
    plans.extend(snapshot_cursors_wire)
    analysis_workload_wire = list(analysis_workload.histories())
    plans.extend(analysis_workload_wire)
    database_sizes_wire = list(database_sizes.histories())
    plans.extend(database_sizes_wire)
    shared_arguments_wire = list(shared_arguments.histories())
    plans.extend(shared_arguments_wire)
    participant_options_wire = list(participant_options.histories())
    plans.extend(participant_options_wire)
    placement_versions_wire = list(placement_versions.histories())
    plans.extend(placement_versions_wire)
    split_aggregates_wire = list(split_aggregates.histories())
    plans.extend(split_aggregates_wire)
    bucket_rewrites_wire = list(bucket_rewrites.histories())
    plans.extend(bucket_rewrites_wire)
    supplied_wire = list(supplied.histories())
    plans.extend(supplied_wire)
    version_phases_wire = list(version_phases.histories())
    plans.extend(version_phases_wire)
    shard_streams_wire = list(shard_streams.histories())
    plans.extend(shard_streams_wire)
    routed_restarts = list(routed_restart.histories())
    plans.extend(routed_restarts)
    routed.extend(h for h in routed_restarts if h.profile == replica.ROUTER)
    sharding_watches = list(stream_sharding.histories())
    plans.extend(sharding_watches)
    external_pipes_wire = list(external_pipes.histories())
    plans.extend(external_pipes_wire)
    resharding_fields_wire = list(resharding_fields.histories())
    plans.extend(resharding_fields_wire)
    shard_fields_wire = list(shard_fields.histories())
    plans.extend(shard_fields_wire)
    placement_types = list(declared_placement.histories())
    plans.extend(placement_types)
    command_aliases_wire = list(command_aliases.histories())
    plans.extend(command_aliases_wire)
    applier_tasks_wire = list(applier_tasks.histories())
    plans.extend(applier_tasks_wire)
    migration_fields_wire = list(migration_fields.histories())
    plans.extend(migration_fields_wire)
    retry_receipts_wire = list(retry_receipts.histories())
    plans.extend(retry_receipts_wire)
    prepared_wire = list(prepared.histories())
    plans.extend(prepared_wire)
    backup_wire = list(backup_barriers.histories())
    plans.extend(backup_wire)
    child_sessions_wire = list(child_sessions.histories())
    plans.extend(child_sessions_wire)
    transaction_types = list(declared_transactions.histories())
    plans.extend(transaction_types)
    exchange_wire = list(exchange.histories())
    plans.extend(exchange_wire)
    cursor_metrics_wire = list(cursor_metrics.histories())
    plans.extend(cursor_metrics_wire)
    index_replies_wire = list(index_replies.histories())
    plans.extend(index_replies_wire)
    request_metadata_wire = list(request_metadata.histories())
    plans.extend(request_metadata_wire)
    tag_wire = list(preference_tags.histories())
    plans.extend(tag_wire)
    hello_fields_wire = list(hello_fields.histories())
    plans.extend(hello_fields_wire)
    legacy_fields_wire = list(legacy_fields.histories())
    plans.extend(legacy_fields_wire)
    scan_resume_wire = list(scan_resume.histories())
    plans.extend(scan_resume_wire)
    empty_timestamps_wire = list(empty_timestamps.histories())
    plans.extend(empty_timestamps_wire)
    role_resources_wire = list(role_resources.histories())
    plans.extend(role_resources_wire)
    storage_statistics_wire = list(storage_statistics.histories())
    plans.extend(storage_statistics_wire)
    catalog_declarations_wire = list(catalog_declarations.histories())
    plans.extend(catalog_declarations_wire)
    catalog_storage_wire = catalog_storage.histories()
    plans.extend(catalog_storage_wire)
    storage_types = list(declared_storage.histories())
    plans.extend(storage_types)
    shard_analysis_wire = list(shard_analysis.histories())
    plans.extend(shard_analysis_wire)
    analysis_raw = list(analysis_command.histories())
    plans.extend(analysis_raw)
    address_rules_wire = list(address_rules.histories())
    plans.extend(address_rules_wire)
    internal_info_wire = list(internal_info.histories())
    plans.extend(internal_info_wire)
    x509_wire = list(certificate_users.histories())
    plans.extend(x509_wire)
    resource_wire = certificate_users.scoped_histories()
    plans.extend(resource_wire)
    logout_wire = [logout.empty()]
    plans.extend(logout_wire)
    identifiers = list(stored_keys.identifier_fields())
    plans.extend(identifiers)
    namespace_wire = namespace_errors.selected(False)
    plans.extend(namespace_wire)
    namespace_routed = namespace_errors.selected(False, router=True)
    plans.extend(namespace_routed)
    encrypted_metadata_wire = list(encrypted_metadata.histories())
    plans.extend(encrypted_metadata_wire)
    router_options_wire = list(router_options.histories())
    plans.extend(router_options_wire)
    inspection_wire = list(inspection.histories())
    plans.extend(inspection_wire)
    renames_wire = list(renames.histories())
    plans.extend(renames_wire)
    engine_case, = sources.rows("storage_options")
    engine_options_wire = list(engine_options.histories(engine_case))
    plans.extend(engine_options_wire)
    removal = retention.schedule()
    plans.append(removal)
    user_restart = user_cases.lifecycle("restart", reopen=True)
    storage = [*storage_histories(), *resets, capped_reopen, collation_reopen, output_reopen]
    storage.append(index_reopen)
    owner_restart = owners.recovery()
    storage.append(owner_restart)
    conversion_restarts = dedicated.recovery()
    storage.extend(conversion_restarts)
    loaded_restarts = dedicated_load.recovery()
    storage.extend(loaded_restarts)
    drain_restarts = dedicated_ranges.recovery()
    storage.extend(drain_restarts)
    auto_restart = dedicated_auto.recovery()
    storage.extend(auto_restart)
    first_restart = dedicated_writes.recovery()
    storage.append(first_restart)
    jumbo_restart = jumbo.recovery()
    storage.extend(jumbo_restart)
    transfer_restarts = shard_transactions.recovery()
    storage.extend(transfer_restarts)
    interrupted_restarts = transfer_restart.histories()
    storage.extend(interrupted_restarts)
    member_restarts = transfer_restart.single_member()
    storage.extend(member_restarts)
    reads_restart = partition_reduce.history(reopen=True)
    storage.append(reads_restart)
    successive_restart = partition_moves.recovery()
    storage.append(successive_restart)
    last_restart = partition_drain.recovery()
    storage.append(last_restart)
    pause_restart = partition_pause.recovery()
    storage.append(pause_restart)
    admission_restart = partition_admission.recovery()
    storage.append(admission_restart)
    indexed_restart = partition_indexes.recovery()
    storage.append(indexed_restart)
    routed_index_restart = owner_indexes.recovery()
    storage.append(routed_index_restart)
    drop_restart = index_removal.recovery()
    storage.append(drop_restart)
    cleanup_restart = index_cleanup.recovery()
    storage.extend(cleanup_restart)
    index_rejoins = index_outage.histories(restore=True)
    storage.extend(index_rejoins)
    move_restart = collection_move.move(restart=True)
    storage.append(move_restart)
    rejoin = outage.loss(restore=True)
    storage.append(rejoin)
    cursor_rejoin = cursor_outage.recovery()
    storage.append(cursor_rejoin)
    storage.append(schema_restart)
    storage.append(text_restart)
    maintenance_restart = maintenance.background(reopen=True)
    storage.append(maintenance_restart)
    storage.append(mapreduce_restart)
    storage.append(proximity_restart)
    storage.append(regions_restart)
    storage.extend(index_restarts)
    storage.append(view_reopen)
    storage.append(role_restart)
    storage.append(user_restart)
    storage.append(store_restart)
    storage.append(cache_reopen)
    storage.append(shape_restart)
    storage.extend(log_restarts)
    storage.append(parameter_restart)
    decimal_restart = decimal_cases.roundtrip(reopen=True)
    storage.append(decimal_restart)
    native_restart = bson_cases.type_cases(reopen=True)
    storage.append(native_restart)
    focused["bson-values"].append(native_restart)
    grid_restart = gridfs.explicit(grid_vectors, "grid_recovery", reopen=True)
    storage.append(grid_restart)
    clean_restart = lifecycle.recovery()
    storage.append(clean_restart)
    series_restart = measurements.recovery()
    storage.append(series_restart)
    clustered_restart = clustered.products(reopen=True)
    storage.append(clustered_restart)
    wildcard_restart = wildcards.products(product_example, True, reopen=True)
    storage.append(wildcard_restart)
    converted_restart = index_conversion.recovery()
    storage.append(converted_restart)
    renames_restart = renames.same("restart", occupied=True, restart=True)
    storage.append(renames_restart)
    engine_options_restart = engine_options.lifecycle(engine_case, True)
    storage.append(engine_options_restart)
    scan_restart = scan_resume.restart()
    storage.append(scan_restart)
    private_controls = {m.SUITE: voter_cases(m) for m in VOTER_CONTROLS}
    private_controls[resharding_fields.CONTROL] = resharding_fields.controlled()
    private_controls[balanced.SUITE] = balanced.wire_cases()
    private_controls[key_vault.SUITE] = key_vault.bootstraps()
    private_controls[queryable.SUITE] = [queryable.bootstrap()]
    private_controls[required_api.SUITE] = list(required_api.histories())
    validate(plans + storage + [p for group in private_controls.values() for p in group]
             + [auth_retries.bootstrap(), lb_programs.bootstrap()], rules)
    ledger.options(plans + storage)
    clients = list(stable_client.ordinary([
        *client_histories(), *bulk_client_histories(), *atomic_client_histories()]))
    operator_driver = list(stable_client.ordinary(operator_clients.pipelines(aggregate)))
    operator_driver.extend(stable_client.ordinary(operator_clients.collections(plans)))
    clients.extend(operator_driver)
    file_clients = list(stable_client.ordinary([gridfs.legacy_client(grid_vectors),
                                                *grid_client.histories(grid_vectors),
                                                *grid_client.broken(sources.rows("gridfs_downloads"))]))
    file_clients.extend(runner_grid.histories())
    file_transfers = list(stable_client.ordinary(grid_copy.histories()))
    file_clients.extend(file_transfers)
    grid_catalogs = grid_catalog.histories()
    file_clients.extend(grid_catalogs)
    grid_widths = grid_numbers.histories()
    file_clients.extend(grid_widths)
    file_handles = list(grid_files.histories(grid_vectors))
    file_clients.extend(file_handles)
    file_edits = list(grid_edits.histories(grid_vectors))
    file_clients.extend(file_edits)
    file_streams = list(grid_streams.histories(grid_vectors))
    file_clients.extend(file_streams)
    file_saves = list(grid_streams.saves(grid_vectors))
    file_clients.extend(file_saves)
    partial_transfers = list(grid_partial.histories())
    file_clients.extend(partial_transfers)
    block_transfers = list(grid_partial.block_histories())
    file_clients.extend(block_transfers)
    rejected_uploads = list(grid_rejection.histories())
    file_clients.extend(rejected_uploads)
    copy_aborts = list(grid_rejection.abort_histories())
    file_clients.extend(copy_aborts)
    aborted_files = grid_abort.histories()
    file_clients.extend(aborted_files)
    timed_files = grid_clock.histories()
    file_clients.extend(timed_files)
    clients.extend(file_clients)
    file_ids = list(stable_client.ordinary(grid_ids.histories()))
    clients.extend(file_ids)
    retry_downloads = list(grid_retries.histories())
    clients.extend(retry_downloads)
    admin_clients = list(node_admin.clients())
    clients.extend(admin_clients)
    rotation_clients = list(stable_client.ordinary([rotation.client()]))
    clients.extend(rotation_clients)
    bson_rotations = list(stable_client.ordinary(rotation_bson.programs()))
    clients.extend(bson_rotations)
    api_clients = list(stable_client.histories())
    clients.extend(api_clients)
    primary_clients = list(api_primary.histories())
    clients.extend(primary_clients)
    api_published = published_api_cases()
    clients.extend(api_published)
    api_pings = list(api_peer.histories())
    clients.extend(api_pings)
    api_connections = list(api_uri.histories())
    clients.extend(api_connections)
    environments = handshake_env.histories()
    clients.extend(environments)
    agents = handshake_env.agent_histories()
    clients.extend(agents)
    command_callbacks = apm.histories()
    clients.extend(command_callbacks)
    observed_reads = monitored_cases()
    clients.extend(observed_reads)
    observed_writes = monitored_write_cases()
    clients.extend(observed_writes)
    observed_batches = monitored_batch_cases()
    clients.extend(observed_batches)
    logged_commands = command_log_cases()
    clients.extend(logged_commands)
    limits = log_limits.histories()
    clients.extend(limits)
    discovery_messages = discovery_log_cases()
    clients.extend(discovery_messages)
    discovery_calls = discovery_callbacks.histories()
    clients.extend(discovery_calls)
    selection_messages = selection_cases()
    clients.extend(selection_messages)
    ordinary_clients = ordinary_connection.histories()
    clients.extend(ordinary_clients)
    topology_callbacks = topology_events.histories()
    clients.extend(topology_callbacks)
    topology_copies = topology_snapshots.histories()
    clients.extend(topology_copies)
    heartbeat_callbacks = heartbeat_modes.histories()
    clients.extend(heartbeat_callbacks)
    topology_messages = topology_logs.histories()
    clients.extend(topology_messages)
    monitor_recoveries = monitor_recovery.histories()
    clients.extend(monitor_recoveries)
    pool_profiles = pool_settings.histories()
    clients.extend(pool_profiles)
    socket_profiles = socket_timeouts.histories()
    clients.extend(socket_profiles)
    elections = primary_change.histories()
    clients.extend(elections)
    runner_programs = [*runner_cases.histories(), *runner_reads(), *runner_sessions.histories(),
                       *runner_sensitive.histories(), *runner_bounds.histories()]
    clients.extend(runner_programs)
    concern_clients = list(stable_client.ordinary(concerns.clients()))
    concern_methods = list(stable_client.ordinary(concern_helpers.clients()))
    concern_clients.extend(concern_methods)
    clients.extend(concern_clients)
    default_clients = list(stable_client.ordinary(defaults.clients()))
    clients.extend(default_clients)
    default_rejections = list(stable_client.ordinary(default_admission.clients()))
    clients.extend(default_rejections)
    topology_clients = list(stable_client.ordinary(topology.clients()))
    clients.extend(topology_clients)
    reconfig_clients = list(secondary_reconfiguration.histories(driver=True))
    clients.extend(reconfig_clients)
    log_clients = list(stable_client.ordinary(oplog.clients()))
    clients.extend(log_clients)
    role_clients = list(stable_client.ordinary(role_cases.clients()))
    clients.extend(role_clients)
    builtin_clients = list(builtin_roles.clients())
    clients.extend(builtin_clients)
    cursor_role_clients = list(cursor_roles.clients())
    clients.extend(cursor_role_clients)
    qualified_client = qualified_roles.Scenario(True).finish()
    clients.append(qualified_client)
    cache_session = router_cache.history()
    clients.append(cache_session)
    user_clients = list(user_cases.clients())
    clients.extend(user_clients)
    secure_clients = list(secure.clients())
    clients.extend(secure_clients)
    operation_clients = [operation_access.run()]
    clients.extend(operation_clients)
    database_helpers = list(database_api.histories())
    clients.extend(database_helpers)
    cert_clients = [certificates.permissions()]
    clients.extend(cert_clients)
    shutdown_denied = lifecycle.denied()
    clients.append(shutdown_denied)
    audit_denied = audit.denied()
    clients.append(audit_denied)
    audit_unavailable = audit.community_client()
    clients.append(audit_unavailable)
    series_clients = list(stable_client.ordinary(measurements.clients(sources.rows("time_series"))))
    series_examples = series_clients.copy()
    series_clients.extend(stable_client.ordinary([series_changes.client()]))
    series_clients.extend(stable_client.ordinary([measurements.client_batches()]))
    clients.extend(series_clients)
    clustered_clients = list(stable_client.ordinary(clustered.clients(sources.rows("clustered"))))
    clients.extend(clustered_clients)
    management_clients = list(stable_client.ordinary(collection_management.histories()))
    clients.extend(management_clients)
    wildcard_clients = list(stable_client.ordinary([wildcards.client()]))
    clients.extend(wildcard_clients)
    owners_clients = list(stable_client.ordinary(owners.clients()))
    clients.extend(owners_clients)
    shard_txn_clients = list(stable_client.ordinary(shard_transactions.clients()))
    interrupted_transfers = transfer_loss.histories()
    clients.extend(interrupted_transfers)
    handoff_clients = transfer_handoff.histories()
    clients.extend(handoff_clients)
    clients.extend(shard_txn_clients)
    enlisted_clients = list(stable_client.ordinary(participant_lookup.clients()))
    clients.extend(enlisted_clients)
    rank_clients = list(stable_client.ordinary(shard_quantiles.clients()))
    clients.extend(rank_clients)
    merged_draw_client = next(stable_client.ordinary([shard_samples.client()]))
    clients.append(merged_draw_client)
    move_client, = stable_client.ordinary([collection_move.client()])
    clients.append(move_client)
    mixed_clients = list(stable_client.ordinary(partition_batches.clients()))
    interrupted_cursors = cursor_outage_client.histories()
    clients.extend(interrupted_cursors)
    clients.extend(mixed_clients)
    grown_client, = stable_client.ordinary([partition_growth.client()])
    clients.append(grown_client)
    atomic_owner, = stable_client.ordinary([partition_atomic.client()])
    clients.append(atomic_owner)
    reduce_client, = stable_client.ordinary([partition_reduce.client()])
    clients.append(reduce_client)
    interval_client, = stable_client.ordinary([interval_moves.client()])
    clients.append(interval_client)
    routed_index_client, = stable_client.ordinary([owner_indexes.client()])
    clients.append(routed_index_client)
    drop_client, = stable_client.ordinary([index_removal.client()])
    clients.append(drop_client)
    exhaust_clients = list(exhaust.clients())
    clients.extend(exhaust_clients)
    descriptions_clients = list(descriptions.clients())
    clients.extend(descriptions_clients)
    modify_options = client_modify.histories()
    session_options = client_txn_opts.histories()
    settings_clients = client_settings.histories() + client_owners.histories() + modify_options + session_options
    clients.extend(settings_clients)
    compression_clients = client_compression.histories()
    compression_pings = compression_ping.histories()
    clients.extend(compression_pings)
    section_clients = message_sections.histories()
    clients.extend(section_clients)
    input_clients = message_inputs.histories()
    clients.extend(input_clients)
    clients.extend(compression_clients)
    codec_clients = list(client_compression.extended())
    clients.extend(codec_clients)
    status_options_clients = list(stable_client.ordinary([status_options.client()]))
    clients.extend(status_options_clients)
    identity_options_clients = [identity_options.client()]
    clients.extend(identity_options_clients)
    directory_clients = [*stable_client.ordinary(command_directory.clients()),
                         *(command_directory.anonymous_client(p) for p in command_directory.SECURED)]
    clients.extend(directory_clients)
    vector_command = bson_vectors.client(vector_rows)
    clients.append(vector_command)
    clients.extend(corpus_clients)
    index_conversion_clients = list(stable_client.ordinary([index_conversion.client()]))
    clients.extend(index_conversion_clients)
    restricted_admin_clients = [restricted_admin.reader()]
    clients.extend(restricted_admin_clients)
    address_rules_clients = [address_rules.permitted()]
    clients.extend(address_rules_clients)
    internal_info_clients = list(stable_client.ordinary([internal_info.client()]))
    clients.extend(internal_info_clients)
    x509_clients = list(certificate_users.all_clients())
    clients.extend(x509_clients)
    resource_clients = certificate_users.registrations()
    clients.extend(resource_clients)
    logout_clients = [logout.reader()]
    clients.extend(logout_clients)
    encrypted_metadata_clients = [*stable_client.ordinary([encrypted_metadata.declare()]), encrypted_metadata.restricted()]
    clients.extend(encrypted_metadata_clients)
    encrypted_catalog_clients = list(stable_client.ordinary(encrypted_catalog.clients()))
    clients.extend(encrypted_catalog_clients)
    router_options_clients = list(stable_client.ordinary([router_options.client()]))
    clients.extend(router_options_clients)
    inspection_clients = list(stable_client.ordinary([inspection.client()]))
    clients.extend(inspection_clients)
    renames_clients = list(stable_client.ordinary(renames.clients()))
    clients.extend(renames_clients)
    engine_options_clients = list(stable_client.ordinary(engine_options.clients(engine_case)))
    clients.extend(engine_options_clients)
    owner_clients = list(session_access.clients())
    owner_clients.append(session_access.inventory())
    clients.extend(owner_clients)
    block_clients = list(write_block.clients())
    clients.extend(block_clients)
    parameter_clients = [*stable_client.ordinary(cluster_parameters.clients()), cluster_parameters.permissions()]
    clients.extend(parameter_clients)
    limit_clients = [*read_limits.clients(), *timeout_counters.histories()]
    clients.extend(limit_clients)
    barrier_clients = list(stable_client.ordinary(locks.clients()))
    clients.extend(barrier_clients)
    backup_clients = list(stable_client.ordinary(backup_barriers.clients()))
    clients.extend(backup_clients)
    cache_clients = list(stable_client.ordinary(plan_cache.clients()))
    clients.extend(cache_clients)
    shape_clients = list(stable_client.ordinary(query_settings.clients()))
    clients.extend(shape_clients)
    analysis_clients = list(analysis_command.clients())
    clients.extend(analysis_clients)
    session_clients = list(stable_client.ordinary([*session_client.histories(), *sessions.clients()]))
    clients.extend(session_clients)
    session_orders = list(session_reuse.histories())
    clients.extend(session_orders)
    checkout_sessions = list(session_checkout.histories())
    clients.extend(checkout_sessions)
    support_sessions = list(session_support.histories())
    clients.extend(support_sessions)
    session_buffers = list(session_buffer.histories())
    clients.extend(session_buffers)
    session_prefs = list(session_preference.histories())
    clients.extend(session_prefs)
    session_routers = list(session_preference.routers())
    clients.extend(session_routers)
    gossip_pairs = list(session_gossip.histories())
    clients.extend(gossip_pairs)
    session_heartbeats = session_heartbeat.histories()
    clients.extend(session_heartbeats)
    parallel_monitors = monitor_progress.histories()
    clients.extend(parallel_monitors)
    forked_sessions = list(session_fork.histories())
    clients.extend(forked_sessions)
    method_sessions = list(session_methods.histories())
    clients.extend(method_sessions)
    command_sessions = list(session_commands.histories())
    clients.extend(command_sessions)
    catalog_sessions = list(session_catalog.histories())
    clients.extend(catalog_sessions)
    namespace_sessions = list(session_namespaces.histories())
    clients.extend(namespace_sessions)
    atomic_sessions = list(session_atomic.histories())
    clients.extend(atomic_sessions)
    gridfs_sessions = list(session_gridfs.histories())
    clients.extend(gridfs_sessions)
    watch_sessions = list(session_watch.histories())
    clients.extend(watch_sessions)
    bulk_sessions = list(session_bulk.histories())
    clients.extend(bulk_sessions)
    direct_clients = client_lifetime.histories() + session_retire.histories()
    clients.extend(direct_clients)
    error_clients = client_errors.histories()
    clients.extend(error_clients)
    store_clients = list(stable_client.ordinary(session_store.clients()))
    clients.extend(store_clients)
    txn_clients = list(stable_client.ordinary(transaction_client.histories()))
    txn_defaults = transaction_defaults.histories()
    txn_clients.extend(txn_defaults)
    txn_rejections = transaction_rejections.histories()
    txn_clients.extend(txn_rejections)
    catalog_transactions = runner_transactions.histories()
    txn_clients.extend(catalog_transactions)
    txn_clients.append(transaction_commit_loss.history())
    callbacks = [*callback_client.histories(), *runner_callbacks.histories()]
    txn_clients.extend(callbacks)
    clients.extend(txn_clients)
    commit_examples = commit_cases()
    clients.extend(commit_examples)
    txn_write_examples = transaction_write_cases()
    clients.extend(txn_write_examples)
    txn_fault_cases = list(transaction_faults.histories())
    clients.extend(txn_fault_cases)
    concern_failures = concern_error_cases()
    clients.extend(concern_failures)
    published_writes = published_retry_cases()
    overload_programs = overload_cases()
    clients.extend(overload_programs)
    txn_overload = overload_transactions()
    clients.extend(txn_overload)
    clients.extend(published_writes)
    retry_clients = list(stable_client.ordinary(retry_client.histories()))
    clients.extend(retry_clients)
    snapshot_clients = list(stable_client.ordinary(snapshot_client.histories()))
    clients.extend(snapshot_clients)
    snapshot_examples = snapshot_cases()
    clients.extend(snapshot_examples)
    snapshot_failures = snapshot_rejections()
    clients.extend(snapshot_failures)
    causal_clients = list(stable_client.ordinary(causal_client.histories()))
    clients.extend(causal_clients)
    causal_examples = causal_cases()
    clients.extend(causal_examples)
    event_clients = list(stable_client.ordinary([*stream_client.histories(), *stream_image_client.histories()]))
    position_clients = list(stream_positions.histories())
    position_clients.extend(stream_initial.histories())
    position_clients.extend(stream_initial.conflicts())
    position_clients.extend(stream_comments.histories())
    position_clients.extend(stream_expired.histories())
    event_clients.extend(position_clients)
    deferred_streams = stream_deferred.histories()
    event_clients.extend(deferred_streams)
    ordinary_streams = aggregate_stream.histories()
    event_clients.extend(ordinary_streams)
    routed_streams = list(stream_routed.histories())
    event_clients.extend(routed_streams)
    split_clients = list(stable_client.ordinary(stream_split.clients()))
    event_clients.extend(split_clients)
    published_streams = watch_cases()
    event_clients.extend(published_streams)
    clients.extend(event_clients)
    plan_clients = list(stable_client.ordinary(explain.clients()))
    meta_clients = list(stable_client.ordinary(metadata.clients()))
    diag_clients = [*stable_client.ordinary(diagnostics.clients()), *plan_clients, *meta_clients]
    clients.extend(diag_clients)
    profile_clients = list(stable_client.ordinary(profiling.clients()))
    clients.extend(profile_clients)
    for module in API_OPTIONS:
        strict_calls = list(module.histories(driver=True))
        clients.extend(strict_calls)
        option_suites[module.SUITE].extend(strict_calls)
    for module in OPTION_TYPES.values():
        option_calls = list(stable_client.ordinary(module.histories(driver=True)))
        clients.extend(option_calls)
        option_suites[module.SUITE].extend(option_calls)
    tail_clients = list(stable_client.ordinary(tail_client.histories()))
    clients.extend(tail_clients)
    cursor_reply = cursor_client.replies()
    cursor_calls = [*stable_client.ordinary(cursor_client.histories()), *setter_mapping.histories(),
                    *stable_client.ordinary(cursor_client.affinity()), cursor_reply]
    find_clients = [*stable_client.ordinary(find_cases.clients()), *stable_client.ordinary(limit_cases.clients()),
                    *cursor_calls]
    projection_clients = list(stable_client.ordinary(projection_cases.clients()))
    find_clients.extend(projection_clients)
    clients.extend(find_clients)
    write_path_clients = list(stable_client.ordinary(write_path_cases.clients()))
    clients.extend(write_path_clients)
    collated_clients = list(stable_client.ordinary((*collation_cases.clients(), *collated_sets.clients(),
                                                      *collated_projections.programs(True))))
    run_clients = list(stable_client.ordinary(collation_runs.histories(driver=True)))
    collated_clients.extend(run_clients)
    linguistic_clients = list(stable_client.ordinary(linguistic_cases.histories(driver=True)))
    collated_clients.extend(linguistic_clients)
    locale_clients = list(stable_client.ordinary(collation_catalog.histories(driver=True)))
    collated_clients.extend(locale_clients)
    paired_indexes = list(stable_client.ordinary(collated_indexes.clients()))
    collated_clients.extend(paired_indexes)
    clients.extend(collated_clients)
    bulk_option_calls = list(stable_client.ordinary(bulk_client.option_histories()))
    clients.extend(bulk_option_calls)
    upsert_calls = [*stable_client.ordinary(bulk_upserts.clients()), *null_upserts.histories(True)]
    clients.extend(upsert_calls)
    size_calls = list(stable_client.ordinary(bulk_sizes.clients()))
    size_calls.extend(stable_client.ordinary(bulk_split_errors.clients()))
    size_calls.extend(stable_client.ordinary(bulk_oversize.clients()))
    size_calls.extend(stable_client.ordinary(bulk_payload.clients()))
    size_calls.extend(stable_client.ordinary(bulk_silent.clients()))
    size_calls.extend(stable_client.ordinary(bulk_namespace.clients()))
    clients.extend(size_calls)
    count_calls = list(stable_client.ordinary(bulk_counts.clients()))
    count_calls.extend(stable_client.ordinary(bulk_duplicates.clients()))
    clients.extend(count_calls)
    page_calls = list(stable_client.ordinary(bulk_pages.clients()))
    clients.extend(page_calls)
    handle_calls = list(bulk_handles.histories())
    clients.extend(handle_calls)
    generated_calls = list(generated_ids.histories())
    clients.extend(generated_calls)
    insert_validation = [insert_details.validation(), *collection_validation.histories(), *insert_details.empty_batches()]
    clients.extend(insert_validation)
    name_checks = list(name_validation.histories())
    name_checks.extend(name_calls.histories())
    clients.extend(name_checks)
    namespace_client = namespace_errors.selected(True)
    clients.extend(namespace_client)
    namespace_routed_client = namespace_errors.selected(True, router=True)
    clients.extend(namespace_routed_client)
    published_batches = published_collection_bulks()
    published_reads = list(stable_client.ordinary(estimated.histories(sources.rows("published_reads"))))
    clients.extend(published_reads)
    key_cases = literal_key_cases()
    clients.extend(key_cases)
    published_updates = update_cases()
    clients.extend(published_updates)
    runner_crud_plans = runner_crud_cases()
    clients.extend(runner_crud_plans)
    runner_crud_names = {r["history"] for r in sources.rows("unified") if r["suite"] == "unified/poc-crud.json"}
    runner_crud_plans.extend(p for p in (*published_updates, *published_reads) if p.name in runner_crud_names)
    failed_clients = list(stable_client.ordinary(bulk_failures.histories(sources.rows("bulk_failures"))))
    clients.extend(failed_clients)
    collision_client, = stable_client.ordinary([write_responses.cursor(collision)])
    clients.append(collision_client)
    hinted_silent = silent_hint_cases()
    clients.extend(hinted_silent)
    preferred = preferred_outputs()
    clients.extend(preferred)
    crud_inputs = sources.rows("crud_programs")
    crud_table = crud_surface.index(sources.rows("crud_bindings"))
    for case in crud_inputs:
        crud_surface.final_call(crud_table, case)
    promoted = list(stable_client.ordinary(crud_programs.histories(crud_inputs)))
    clients.extend(promoted)
    crud_contrasts = crud_pairs.programs(crud_table)
    clients.extend(crud_contrasts)
    collection_batches = [*collection_bulk.histories(), *published_batches]
    clients.extend(collection_batches)
    output_clients = list(stable_client.ordinary(output_client.histories()))
    merge_clients = list(stable_client.ordinary(merge_cases.clients()))
    output_clients.extend(merge_clients)
    clients.extend(output_clients)
    crud_clients = list(stable_client.ordinary(crud_cases.clients()))
    date_clients = list(stable_client.ordinary(date_cases.clients()))
    crud_clients.extend(date_clients)
    clients.extend(crud_clients)
    catalog_clients = list(stable_client.ordinary(catalog_client.histories()))
    catalog_clients.extend(stable_client.ordinary(index_controls.histories()))
    clients.extend(catalog_clients)
    direct_collections = list(stable_client.ordinary(collection_api.histories()))
    clients.extend(direct_collections)
    schema_clients = list(stable_client.ordinary(schema_cases.clients()))
    clients.extend(schema_clients)
    text_clients = list(stable_client.ordinary(fulltext_cases.clients()))
    clients.extend(text_clients)
    mapreduce_clients = list(stable_client.ordinary(map_reduce.clients()))
    clients.extend(mapreduce_clients)
    script_clients = list(stable_client.ordinary(scripting_cases.clients()))
    clients.extend(script_clients)
    stats_access = query_stats.access()
    clients.append(stats_access)
    stats_privileges = query_grants.histories()
    clients.extend(stats_privileges)
    maintenance_clients = [*stable_client.ordinary(maintenance.clients()), maintenance.retrying(), maintenance.permissions()]
    clients.extend(maintenance_clients)
    quorum_clients = list(stable_client.ordinary([index_quorum.client()]))
    clients.extend(quorum_clients)
    voter_clients = list(stable_client.ordinary([voters.client()]))
    member_clients = list(stream_members.histories())
    voter_clients.extend(member_clients)
    clients.extend(voter_clients)
    disabled_clients = list(stable_client.ordinary(scripting_cases.disabled_clients()))
    clients.extend(disabled_clients)
    proximity_clients = list(stable_client.ordinary(geo_near_cases.clients()))
    clients.extend(proximity_clients)
    regions_clients = list(stable_client.ordinary(geo_cases.clients()))
    clients.extend(regions_clients)
    search_clients = list(stable_client.ordinary(search_indexes.clients()))
    clients.extend(search_clients)
    admin_events = list(monitored_admin.histories())
    clients.extend(admin_events)
    replica_events = monitored_replica.history(driver=True)
    clients.append(replica_events)
    router_events = list(monitored_router.histories())
    interruption = monitored_interrupt.history()
    clients.append(interruption)
    clients.extend(router_events)
    hosted_clients = list(stable_client.ordinary(search_indexes.stage_clients()))
    clients.extend(hosted_clients)
    service_clients = list(stable_client.ordinary(search_service.clients()))
    clients.extend(service_clients)
    cluster_clients = list(stable_client.ordinary(cluster_catalog.clients()))
    clients.extend(cluster_clients)
    analyzer_clients = list(stable_client.ordinary(query_analyzer.clients()))
    analyzer_clients.append(query_analyzer.permissions())
    clients.extend(analyzer_clients)
    filtered_clients = list(stable_client.ordinary(index_conditions.clients()))
    clients.extend(filtered_clients)
    view_clients = list(stable_client.ordinary(view_cases.clients()))
    clients.extend(view_clients)
    facet_clients = list(stable_client.ordinary(facet_cases.clients()))
    clients.extend(facet_clients)
    bucket_clients = list(stable_client.ordinary(bucket_cases.clients()))
    clients.extend(bucket_clients)
    array_clients = list(stable_client.ordinary([*array_cases.clients(), *array_cases.set_clients()]))
    clients.extend(array_clients)
    for key, module in AGGREGATE_FAMILIES.items():
        monitored = list(stable_client.ordinary(module.clients()))
        clients.extend(monitored)
        focused[key].extend(monitored)
    bit_clients = list(stable_client.ordinary(bit_cases.clients()))
    clients.extend(bit_clients)
    sample_clients = list(stable_client.ordinary(sample_plans.clients()))
    clients.extend(sample_clients)
    window_clients = list(stable_client.ordinary(window_cases.clients()))
    clients.extend(window_clients)
    constraint_clients = list(stable_client.ordinary(operator_trials.clients()))
    distinct_clients = list(distinct_cases.histories(distinct_rows, driver=True))
    clients.extend(distinct_clients)
    cover_clients = list(covered_paths.histories(driver=True))
    clients.extend(cover_clients)
    tuple_clients = list(compound_unique.histories(driver=True))
    clients.extend(tuple_clients)
    element_clients = list(element_cases.histories(element_rows, driver=True))
    clients.extend(element_clients)
    calendar_clients = list(calendar_grids.histories(driver=True))
    clients.extend(calendar_clients)
    clients.extend(constraint_clients)
    join_clients = list(stable_client.ordinary(join_cases.clients()))
    clients.extend(join_clients)
    route_clients = list(stable_client.ordinary(routing.clients()))
    clients.extend(route_clients)
    route_clients.extend(c for c in constraint_clients if c.profile == replica.ROUTER)
    router_transaction_clients = list(routed_txn.clients())
    clients.extend(router_transaction_clients)
    paired_router_clients = list(routed_txn.clients(True))
    clients.extend(paired_router_clients)
    transaction_samples = transaction_selection.histories()
    clients.extend(transaction_samples)
    prepared_distinct = distinct_priming.histories()
    clients.extend(prepared_distinct)
    pins = pinning_cases()
    clients.extend(pins)
    placement_clients = list(stable_client.ordinary(placement_cases.clients()))
    clients.extend(placement_clients)
    routed_series_clients = list(stable_client.ordinary([series_routing.client(), series_routing.client_batches()]))
    clients.extend(routed_series_clients)
    range_clients = list(stable_client.ordinary(range_cases.clients()))
    clients.extend(range_clients)
    refinement_clients = list(stable_client.ordinary(refinement.clients()))
    clients.extend(refinement_clients)
    redistribution_clients = list(stable_client.ordinary(redistribution.clients()))
    clients.extend(redistribution_clients)
    routing_admin_clients = list(stable_client.ordinary(routing_admin.clients()))
    clients.extend(routing_admin_clients)
    decimal_clients = list(stable_client.ordinary([decimal_cases.client()]))
    decimal_clients.extend(decimal_client_inputs)
    clients.extend(decimal_clients)
    lag_clients = isolation_client.histories()
    private_controls[sync_chaining.SUITE].extend(lag_clients)
    scans = list(member_scan.histories())
    private_controls[member_discovery.SUITE].extend(scans)
    private_controls[balanced.SUITE].append(balanced.client())
    balanced_observers = balanced_logs.histories()
    private_controls[balanced_logs.SUITE] = balanced_observers
    key_clients = vault_programs()
    private_controls[key_vault.SUITE].extend(key_clients)
    machine = oidc.histories()
    private_controls[oidc.SUITE] = machine
    qe_clients = queryable_programs()
    example_names = {name for row in sources.rows("encryption_prose") for name in row["histories"]}
    encryption_examples = [p for p in (*key_clients, *qe_clients) if p.name in example_names]
    if len(encryption_examples) != len(example_names) or not encryption_examples:
        raise ValueError("unregistered client encryption example")
    import conditional
    conditional.validate_references(sources.rows("conditional"), [*key_clients, *qe_clients])
    private_controls[queryable.SUITE].extend(qe_clients)
    authenticated_api = required_api.authenticated()
    private_controls[required_api.SUITE].append(authenticated_api)
    validate([*clients, *lag_clients, balanced.client(), *balanced_observers, *key_clients, *machine, *qe_clients,
              authenticated_api, *scans],
             rules, "client")
    examples = published_examples(clients, programs, sources.rows("assertions"))
    guards = {c.name: ("versioned_api/" + c.suite + ".json", c.index, c.parameters)
              for c in api_peer.CASES if c.suite}
    pools = pool_programs(rules)
    controlled = pool_programs(rules, pool_faults.SUITE)
    helpers = public_programs(rules, driver_helpers.SUITE, helper_programs())
    authenticated = [auth_retries.bootstrap(), *public_programs(rules, auth_retries.SUITE, auth_retries.histories())]
    monitored = public_programs(rules, auth_monitor.SUITE, monitoring_programs())
    proxied = [lb_programs.bootstrap(), *public_programs(rules, lb_programs.SUITE, lb_programs.histories())]
    native = native_programs(rules, programs)
    prose, prose_faults = crud_prose.validate(sources.rows("crud_prose"), clients, native, rules)
    targets = native_programs(rules, programs, server_routers)
    watches, watch_faults, watch_router_faults = stream_prose.validate(
        sources.rows("stream_prose"), clients, native, targets, rules)
    discovery = native_programs(rules, programs, server_discovery)
    transaction_suites = transaction_prose.validate(sources.rows("transaction_prose"), {
        transaction_selection.SUITE: [routed_txn.bootstrap(), *transaction_samples],
        transaction_defaults.SUITE: [replica.bootstrap(), *txn_defaults],
        "callbacks": callbacks,
        "transaction-backoff": [p for p in native if transaction_backoff.selected(p)],
        "transaction-timeout": [p for p in native if transaction_timeout.selected(p)],
        "callback-results": [h for h in helpers if set(h.steps[0].rules) &
                             {driver_helpers.CUSTOM_ERROR, driver_helpers.CUSTOM_VALUE}],
        "transaction-pool": [h for h in helpers if set(h.steps[0].rules) &
                             {driver_helpers.TRANSACTION_POOL, driver_helpers.POOL_CONTROL}],
    }, rules)
    retry_suites = retry_prose.validate(sources.rows("retry_prose"), {
        "retry-routers": [p for p in targets if router_retries.selected(p)],
        "retry-sequences": [p for p in native if getattr(p, "suite", None) in retry_sequences.SUITES],
        "retry-members": [p for p in native if retry_members.selected(p)],
        "retry-pool": [p for p in discovery if retry_pool.selected(p)],
        "retry-cmap": [h for h in helpers if set(h.steps[0].rules) &
                       {driver_helpers.RETRY_READ, driver_helpers.RETRY_WRITE}],
    }, rules)
    deployed = {p.name: p.profile for p in
                plans + clients + storage + pools + native + targets + discovery + controlled + helpers
                + authenticated + monitored + proxied + balanced_observers + key_clients + machine + qe_clients}
    unified.validate_links(sources.rows("unified"), deployed, peers, guards)
    # Focused iteration uses the same steps and predicates as the full run.
    # Keep clock-dependent read workloads, background purges and restarts
    # in their own suites and in the default gate.
    deferred = {h.name for h in (*deadlines, *limit_clients, expiry.observe(), removal)}
    deferred.update(h.name for h in sample_data)
    deferred.update(h.name for h in explicit_samples)
    deferred.update(h.name for h in analysis_workload_wire if h.profile == replica.ROUTER)
    timed = redistribution.automatic()
    changes = redistribution_wire + redistribution_clients
    deferred.update(h.name for h in changes if long_replacement(h))
    deferred.update(h.name for h in moves if long_replacement(h))
    deferred.update(h.name for h in loaded if long_replacement(h))
    deferred.update(h.name for h in evacuated if long_replacement(h))
    deferred.add(move_client.name)
    deferred.update(h.name for group in option_suites.values() for h in group if long_replacement(h))
    deferred.add(default_admission.PAIR)
    controls = [h for h in changes if not long_replacement(h)]
    raw = [h for h in plans if not any(type(s) is shard_analysis.Analyze for s in h.steps)]
    fast = [h for h in raw + clients if h.name not in deferred and h.profile != replica.VOTERS]
    return {"wire": raw, "catalog": catalog, "bulk": bulk, "storage": storage, "client": clients,
            "fast": fast, "published-examples": examples,
            "pool-events": pools, fail_points.SUITE: test_control_programs(rules),
            server_faults.SUITE: native, server_routers.SUITE: targets,
            server_discovery.SUITE: discovery,
            pool_faults.SUITE: controlled,
            driver_helpers.SUITE: helpers,
            vector_helpers.SUITE: [p for p in helpers if p.name == vector_helpers.NAME],
            handshake_helpers.SUITE: [p for p in helpers if p.suite == handshake_helpers.SUITE],
            metadata_updates.SUITE: [p for p in helpers if p.suite == metadata_updates.SUITE],
            plain_validation.SUITE: [p for p in helpers if p.suite == plain_validation.SUITE],
            selection_prose.SUITE: [p for p in helpers if p.suite == selection_prose.SUITE],
            heartbeat_prose.SUITE: [p for p in helpers if p.suite == heartbeat_prose.SUITE],
            monitor_scenarios.SUITE: [p for p in helpers if p.suite == monitor_scenarios.SUITE],
            timeout_prose.BATCHES: [p for p in helpers if p.suite == timeout_prose.BATCHES],
            timeout_transactions.SUITE: [p for p in helpers if p.suite == timeout_transactions.SUITE],
            timeout_gridfs.SUITE: [p for p in helpers if p.suite == timeout_gridfs.SUITE],
            timeout_streams.SUITE: [p for p in helpers if p.suite == timeout_streams.SUITE],
            timeout_tailable.SUITE: [p for p in helpers if p.suite == timeout_tailable.SUITE],
            timeout_vault.SUITE: [p for p in helpers if p.suite == timeout_vault.SUITE],
            oidc_human.SUITE: [p for p in helpers if p.suite == oidc_human.SUITE],
            trace_prose.SUITE: [p for p in helpers if p.suite == trace_prose.SUITE],
            trace_fields.SUITE: [p for p in helpers if p.suite == trace_fields.SUITE],
            trace_errors.SUITE: [p for p in helpers if p.suite == trace_errors.SUITE],
            trace_cursors.SUITE: [p for p in helpers if p.suite == trace_cursors.SUITE],
            catalog_deadlines.SUITE: [p for p in helpers if p.suite == catalog_deadlines.SUITE],
            read_deadlines.SUITE: [p for p in helpers if p.suite == read_deadlines.SUITE],
            budget_options.SUITE: [p for p in helpers if p.suite == budget_options.SUITE],
            budget_sessions.SUITE: [p for p in helpers if p.suite == budget_sessions.SUITE],
            pool_queue.SUITE: [p for p in helpers if p.suite == pool_queue.SUITE],
            pool_lifetime.SUITE: [p for p in helpers if p.suite == pool_lifetime.SUITE],
            logical_end.SUITE: [p for p in helpers if p.suite == logical_end.SUITE],
            monitor_deadlines.SUITE: [p for p in helpers if p.suite == monitor_deadlines.SUITE],
            socket_deadlines.SUITE: [p for p in helpers if p.suite == socket_deadlines.SUITE],
            search_helpers.SUITE: [p for p in helpers if p.suite == search_helpers.SUITE],
            pool_logging.SUITE: [p for p in helpers if p.suite == pool_logging.SUITE],
            cmap_scripts.SUITE: [p for p in helpers if p.suite == cmap_scripts.SUITE],
            srv_validators.SUITE: [p for p in helpers if p.suite == srv_validators.SUITE],
            srv_rescans.SUITE: [p for p in helpers if p.suite == srv_rescans.SUITE],
            retry_origin.SUITE: [p for p in helpers if p.suite == retry_origin.SUITE],
            selection_waiters.SUITE: [p for p in helpers if p.suite == selection_waiters.SUITE],
            establishment_limits.SUITE: [p for p in helpers if p.suite == establishment_limits.SUITE],
            scan_cooldown.SUITE: [p for p in helpers if p.suite == scan_cooldown.SUITE],
            foreground_checks.SUITE: [p for p in helpers if p.suite == foreground_checks.SUITE],
            overload_options.SUITE: [p for p in helpers if p.suite == overload_options.SUITE],
            prewrite_labels.SUITE: [p for p in helpers if p.suite == prewrite_labels.SUITE],
            service_certificates.SUITE: [p for p in helpers if p.suite == service_certificates.SUITE],
            reply_sections.SUITE: [p for p in helpers if p.suite == reply_sections.SUITE],
            pool_preparation.SUITE: [p for p in helpers if p.suite == pool_preparation.SUITE],
            session_identities.SUITE: [p for p in helpers if p.suite == session_identities.SUITE],
            ocsp_paths.SUITE: [p for p in helpers if p.suite == ocsp_paths.SUITE],
            ocsp_staples.SUITE: [p for p in helpers if p.suite == ocsp_staples.SUITE],
            scram_reconnect.SUITE: [p for p in helpers if p.suite == scram_reconnect.SUITE],
            oidc_files.SUITE: [p for p in helpers if p.suite == oidc_files.SUITE],
            oidc_providers.SUITE: [p for p in helpers if p.suite == oidc_providers.SUITE],
            aws_conversation.SUITE: [p for p in helpers if p.suite == aws_conversation.SUITE],
            aws_refresh.SUITE: [p for p in helpers if p.suite == aws_refresh.SUITE],
            sfp_connectivity.SUITE: [p for p in helpers if p.suite == sfp_connectivity.SUITE],
            retry_budget.SUITE: [p for p in helpers if p.suite == retry_budget.SUITE],
            generic_commands.SUITE: [p for p in helpers if p.suite == generic_commands.SUITE],
            dbrefs.SUITE: [p for p in helpers if p.suite == dbrefs.SUITE],
            uuid_binary.SUITE: [p for p in helpers if p.suite == uuid_binary.SUITE],
            enumerate_collections.SUITE: [p for p in helpers if p.suite == enumerate_collections.SUITE],
            catalog_enumeration.SUITE: [p for p in helpers if p.suite == catalog_enumeration.SUITE],
            ocsp_prose.SUITE: [p for p in helpers if p.suite == ocsp_prose.SUITE],
            scram_prose.SUITE: [p for p in helpers if p.suite == scram_prose.SUITE],
            background_auth.SUITE: [p for p in helpers if p.suite == background_auth.SUITE],
            secondary_seeds.SUITE: [p for p in helpers if p.suite == secondary_seeds.SUITE],
            server_choice.SUITE: [p for p in helpers if p.suite == server_choice.SUITE],
            lag_prose.SUITE: [p for p in helpers if p.suite == lag_prose.SUITE],
            socks_prose.SUITE: [p for p in helpers if p.suite == socks_prose.SUITE],
            timeout_prose.SELECTION: [p for p in helpers if p.suite == timeout_prose.SELECTION],
            **transaction_suites,
            transaction_rejections.SUITE: [replica.bootstrap(), *txn_rejections],
            auth_retries.SUITE: authenticated,
            auth_monitor.SUITE: monitored,
            timeout_auth.SUITE: [p for p in monitored if p.suite == timeout_auth.SUITE],
            lb_programs.SUITE: proxied,
            "schema": schema_wire + schema_clients + [schema_restart],
            "text-search": text_wire + text_clients + [text_restart],
            "map-reduce": mapreduce_wire + mapreduce_clients + [mapreduce_restart],
            "scripting": script_wire + script_clients,
            "query-stats": [*stats_wire, stats_access, *stats_privileges],
            "driver-operators": operator_driver,
            "maintenance": maintenance_wire + maintenance_clients + [maintenance_restart],
            "index-quorum": [create_quorum] + quorum_wire + quorum_clients,
            "live-quorum": [voters.bootstrap(), *building],
            replica_options.SUITE: replica_options_wire,
            index_progress.SUITE: [voters.bootstrap(), build_progress],
            "voter-maintenance": [voters.bootstrap(), voters.maintenance()],
            "voter-sync": [voters.bootstrap(), voters.sync_primary()],
            grid_abort.SUITE: aborted_files,
            grid_clock.SUITE: timed_files,
            "gridfs": [legacy_file, file_errors, *file_clients, *file_ids, grid_restart, *retry_downloads],
            grid_copy.SUITE: file_transfers,
            grid_catalog.SUITE: grid_catalogs,
            grid_numbers.SUITE: grid_widths,
            grid_files.SUITE: file_handles,
            grid_edits.SUITE: file_edits,
            grid_streams.SUITE: file_streams,
            "grid-saves": file_saves,
            grid_partial.SUITE: partial_transfers,
            "grid-blocks": block_transfers,
            grid_rejection.SUITE: rejected_uploads,
            "grid-abort": copy_aborts,
            "grid-retries": retry_downloads,
            "grid-ids": file_ids,
            "node-admin": [*admin_actions, *admin_clients],
            "log-rotation": [*rotations, *rotation_clients],
            "log-diagnostics": list(rotation_diagnostics),
            "log-comments": raw_rotations + bson_rotations,
            "certificates": [*reloads, *cert_clients],
            "shutdown": [*shutdowns, clean_restart, shutdown_denied],
            "audit": [*audits, audit_denied, audit_unavailable],
            "time-series": [*series, *series_clients, series_restart],
            "clustered": [*clustered_wire, *clustered_clients, clustered_restart],
            "collection-management": [*clustered_clients, *series_examples, *management_clients],
            "wildcards": [*wildcard_wire, *wildcard_clients, wildcard_restart],
            "owners": [*owners_wire, *owners_clients, owner_restart],
            dedicated.SUITE: [owners.bootstrap(), *conversions, *conversion_restarts],
            dedicated_load.SUITE: [owners.bootstrap(), *loaded, *loaded_restarts],
            dedicated_ranges.SUITE: [owners.bootstrap(), *draining, *drain_restarts],
            dedicated_auto.SUITE: [owners.bootstrap(), *evacuated, *auto_restart],
            "deletion-tasks": [owners.bootstrap(), *(p for p in (*evacuated, *last_ranges)
                                                     if any(dedicated_auto.ORPHANS in s.rules for s in p.steps))],
            dedicated_writes.SUITE: [owners.bootstrap(), *first_writes, first_restart],
            jumbo.SUITE: [owners.bootstrap(), *jumbo_wire, *jumbo_restart],
            shard_transactions.SUITE: [owners.bootstrap(), *shard_txn_wire, *shard_txn_clients],
            shard_statistics.SUITE: [owners.bootstrap(), *shard_counters],
            participant_lookup.SUITE: [owners.bootstrap(), *enlisted, *enlisted_clients],
            shard_quantiles.SUITE: [owners.bootstrap(), *rank_merges, *rank_clients],
            shard_samples.SUITE: [owners.bootstrap(), merged_draws, merged_draw_client],
            shard_admission.SUITE: prospective,
            transfer_loss.SUITE: [owners.bootstrap(), *interrupted_transfers],
            transfer_handoff.SUITE: [two_routers, *handoff_clients],
            "transfer-clients": [owners.bootstrap(), *shard_txn_clients, *interrupted_transfers,
                                 two_routers, *handoff_clients],
            transfer_restart.SUITE: [owners.bootstrap(), *interrupted_restarts],
            transfer_restart.SINGLE: [owners.bootstrap(), *member_restarts],
            shard_transactions.RECOVERY: [owners.bootstrap(), *transfer_restarts],
            "collection-move": moves,
            "move-recovery": [move_restart, move_client],
            "partitions": list(split_owners),
            metadata_indexes.SUITE: [owners.bootstrap(), *index_diagnostics],
            "partition-loss": [loss, rejoin],
            cursor_outage.SUITE: [owners.bootstrap(), *cursor_losses, cursor_rejoin],
            cursor_outage_client.SUITE: [owners.bootstrap(), *interrupted_cursors],
            "partition-batches": mixed + mixed_clients,
            "intervals": intervals + [interval_client],
            "partition-growth": growth + [grown_client],
            partition_moves.SUITE: [owners.bootstrap(), *successive_moves, successive_restart],
            partition_distribution.SUITE: [owners.bootstrap(), *ownership_stats],
            partition_drain.SUITE: [owners.bootstrap(), *last_ranges, last_restart],
            partition_pause.SUITE: [owners.bootstrap(), *paused_ranges, pause_restart],
            partition_cleanup.SUITE: [owners.bootstrap(), *manual_ranges],
            partition_admission.SUITE: [owners.bootstrap(), *manual_admission, admission_restart],
            partition_indexes.SUITE: [owners.bootstrap(), *indexed_ranges, indexed_restart],
            owner_indexes.SUITE: [owners.bootstrap(), *routed_indexes, routed_index_restart, routed_index_client],
            index_removal.SUITE: [*drop_local, owners.bootstrap(), *drop_routed, drop_restart, drop_client],
            index_cleanup.SUITE: [owners.bootstrap(), *cleanup_routed, *cleanup_restart],
            index_outage.SUITE: [owners.bootstrap(), *index_losses, *index_rejoins],
            "partition-atomic": [routed_atomic, atomic_owner],
            "partition-results": [distributed_reads, reduce_client, reads_restart],
            "owner-changes": [owners.transfer(), owners.drain(), owners.drain(paused=True),
                              *final_chunks, owners_clients[-1]],
            "exhaust": [*exhaust_wire, *exhaust_clients],
            "boundaries": [*boundaries_wire],
            "descriptions": [*descriptions_wire, *descriptions_clients],
            "driver-settings": settings_clients,
            "modify-options": modify_options,
            "session-options": session_options,
            "legacy-handshake": [*legacy_handshake_wire],
            "compression": [*compression_wire, *compression_clients],
            "compression-client": compression_clients,
            compression_ping.SUITE: compression_pings,
            message_sections.SUITE: section_clients,
            message_inputs.SUITE: input_clients,
            wire_compression.SUITE: [*compression_wire, *codec_wire, *compression_clients, *codec_clients],
            "status-options": [*status_options_wire, *status_options_clients],
            "identity-options": [*identity_options_wire, *identity_options_clients],
            command_directory.SUITE: [*directory_wire, *directory_clients],
            bson_vectors.SUITE: [vector_wire, vector_command],
            corpus_storage.SUITE: [*corpus_wire, *corpus_clients],
            "index-conversion": [*index_conversion_wire, *index_conversion_clients, converted_restart],
            "restricted-admin": [*restricted_admin_wire, *restricted_admin_clients],
            forwarded_options.SUITE: forwarded_options_wire,
            session_context.SUITE: session_context_wire,
            search_service.SUITE: search_service_wire + service_clients,
            query_telemetry.SUITE: query_telemetry_wire,
            index_forms.SUITE: index_forms_wire,
            snapshot_cursors.SUITE: snapshot_cursors_wire,
            analysis_workload.SUITE: analysis_workload_wire,
            database_sizes.SUITE: database_sizes_wire,
            shared_arguments.SUITE: shared_arguments_wire,
            participant_options.SUITE: participant_options_wire,
            placement_versions.SUITE: placement_versions_wire,
            split_aggregates.SUITE: split_aggregates_wire,
            bucket_rewrites.SUITE: bucket_rewrites_wire,
            supplied.SUITE: supplied_wire,
            version_phases.SUITE: version_phases_wire,
            shard_streams.SUITE: shard_streams_wire,
            routed_restart.SUITE: routed_restarts,
            stream_sharding.SUITE: sharding_watches,
            external_pipes.SUITE: external_pipes_wire,
            resharding_fields.SUITE: resharding_fields_wire,
            shard_fields.SUITE: shard_fields_wire,
            declared_placement.SUITE: placement_types,
            command_aliases.SUITE: command_aliases_wire,
            applier_tasks.SUITE: applier_tasks_wire,
            migration_fields.SUITE: migration_fields_wire,
            retry_receipts.SUITE: retry_receipts_wire,
            prepared.SUITE: prepared_wire,
            child_sessions.SUITE: child_sessions_wire,
            declared_transactions.SUITE: transaction_types,
            exchange.SUITE: exchange_wire,
            cursor_metrics.SUITE: cursor_metrics_wire,
            index_replies.SUITE: index_replies_wire,
            request_metadata.SUITE: request_metadata_wire,
            preference_tags.SUITE: tag_wire,
            hello_fields.SUITE: hello_fields_wire,
            legacy_fields.SUITE: legacy_fields_wire,
            scan_resume.SUITE: [*scan_resume_wire, scan_restart],
            empty_timestamps.SUITE: empty_timestamps_wire,
            role_resources.SUITE: role_resources_wire,
            storage_statistics.SUITE: storage_statistics_wire,
            catalog_declarations.SUITE: catalog_declarations_wire,
            catalog_storage.SUITE: catalog_storage_wire,
            declared_storage.SUITE: storage_types,
            encrypted_crud.SUITE: encrypted_crud_wire,
            encrypted_catalog.SUITE: encrypted_catalog_wire + encrypted_catalog_clients,
            oplog_replay.SUITE: oplog_replay_wire,
            collection_guards.SUITE: identity_wire,
            collection_guards.STATEMENTS: numbered_wire,
            "shard-analysis": [*shard_analysis_wire],
            analysis_command.SUITE: analysis_raw + analysis_clients,
            "address-rules": [*address_rules_wire, *address_rules_clients],
            "internal-info": [*internal_info_wire, *internal_info_clients],
            "x509": [*x509_wire, *x509_clients],
            certificate_users.SCOPE_SUITE: [*resource_wire, *resource_clients],
            "logout": [*logout_wire, *logout_clients],
            "encrypted-metadata": [*encrypted_metadata_wire, *encrypted_metadata_clients],
            "router-options": [*router_options_wire, *router_options_clients],
            "inspection": [*inspection_wire, *inspection_clients],
            "renames": [*renames_wire, *renames_clients, renames_restart],
            "engine-options": [*engine_options_wire, *engine_options_clients, engine_options_restart],
            "ttl-removal": [removal],
            "series-routing": routed_series + routed_series_clients,
            "voters": voter_wire + voter_clients + pooled_clients(replica.VOTERS),
            **private_controls,
            "encryption-prose": [*key_vault.bootstraps(), queryable.bootstrap(), *encryption_examples],
            "vault-names": [queryable.bootstrap(), *(p for p in qe_clients if p.name.startswith("qe-vault-namespace-"))],
            "encryption-options": [queryable.bootstrap(), *(p for p in qe_clients
                                                            if p.name.startswith("qe-shared-settings-"))],
            "no-scripting": disabled_wire + disabled_clients,
            "proximity": proximity_wire + proximity_clients + [proximity_restart],
            "regions": regions_wire + regions_clients + [regions_restart],
            "search-indexes": search_wire + search_clients,
            "search-stages": hosted_wire + hosted_clients,
            "cluster-catalog": cluster_replica + cluster_routed + cluster_clients,
            "query-analyzer": analyzer_wire + analyzer_clients,
            "query-samples": [*sample_data, *explicit_samples],
            sample_markers.SUITE: [*explicit_samples, *sample_edges],
            "router": routed + route_clients,
            "router-transactions": router_transactions + router_transaction_clients,
            "two-routers": [routed_txn.bootstrap(), *paired_router_clients],
            routed_txn.HANDOFF: [routed_txn.bootstrap(), *router_recovery],
            "pinning": [routed_txn.bootstrap(), *pins],
            "routing-admin": routing_admin_wire + routing_admin_clients,
            "redistribution": changes, "unsharding": [h for h in changes if unshards(h)],
            "reshard-control": controls, "reshard-clock": [timed],
            "reshard-decisions": [*redistribution.schedules(), *redistribution.cloned()],
            "refinement": refinement_wire + refinement_clients,
            "placement": placement + placement_clients,
            "ranges": ranges + range_clients,
            "aggregate": aggregate, "stable": stable + api_clients, "concern": concern + concern_clients,
            concern_options.SUITE: concern_options_wire,
            concern_helpers.SUITE: concern_methods,
            named_concerns.SUITE: named_wire,
            routed_concerns.SUITE: routed_modes,
            read_admission.SUITE: read_concern_wire,
            applied_defaults.SUITE: applied_wire,
            concern_rejections.SUITE: concern_rejections_wire,
            admission.SUITE: admission_wire,
            operational_options.SUITE: operational_wire,
            api_exclusions.SUITE: [*api_exclusion_wire, *primary_clients],
            monitored_admin.SUITE: admin_events,
            monitored_replica.SUITE: [replica.bootstrap(), replica_controls, replica_events],
            monitored_router.SUITE: [routing.bootstrap(), *router_events],
            result_cases.SUITE: reply_fields,
            "reply-conditions": [p for p in plans + storage
                                 if any(reply_observations.selected(s) for s in p.steps)],
            api_continuations.SUITE: continuations,
            api_continuations.COMMANDS: [*strict_commands, certificate_users.versioned(), *concern_rejections_wire],
            "replica": rs + [shape_restart, *log_restarts, parameter_restart]
                       + [c for c in clients if c.profile == "replica"],
            "cluster-parameters": [*parameter_local, *parameters, parameter_restart, *parameter_clients],
            "read-limits": deadlines + limit_clients,
            "defaults": global_defaults + default_clients,
            default_propagation.SUITE: [default_restart, propagated],
            default_admission.SUITE: [default_errors, *default_endpoints, *default_rejections],
            "topology": members + topology_clients + [replica_events],
            forced_stepdown.SUITE: forced,
            secondary_reconfiguration.SUITE: reconfig_wire + reconfig_clients,
            "oplog": log_admin + log_clients + log_restarts,
            "roles": roles + role_clients + [role_restart],
            builtin_roles.SUITE: builtin + builtin_clients,
            cursor_roles.SUITE: cursor_role_clients,
            qualified_roles.SUITE: [qualified_wire, qualified_client],
            router_cache.SUITE: [cache_session],
            "users": users + user_clients + [user_restart],
            "secure": encrypted + secure_clients,
            database_api.SUITE: database_helpers,
            "session-access": access_setup + owner_clients,
            operation_access.SUITE: access_setup + operation_clients,
            "write-block": blocks + block_clients,
            "locks": barriers + barrier_clients,
            backup_barriers.SUITE: backup_wire + backup_clients,
            "interrupt": [*interruptions, interruption],
            "cache": caches + cache_clients + [cache_reopen],
            "query-settings": [shape_local] + shapes + shape_clients + [shape_restart],
            "sessions": session_wire + session_clients,
            session_reuse.SUITE: session_orders,
            session_checkout.SUITE: checkout_sessions,
            session_support.SUITE: support_sessions,
            session_buffer.SUITE: session_buffers,
            session_preference.SUITE: session_prefs,
            session_preference.ROUTERS: [session_router_init, *session_routers],
            session_gossip.SUITE: gossip_pairs,
            session_heartbeat.SUITE: session_heartbeats,
            monitor_progress.SUITE: [routed_txn.bootstrap(), *parallel_monitors],
            session_fork.SUITE: forked_sessions,
            session_methods.SUITE: method_sessions,
            "session-prose": session_prose.validate(sources.rows("session_prose"), clients, rules),
            session_methods.CLEANUP: [*method_sessions, *command_sessions, *catalog_sessions, *namespace_sessions,
                                      *atomic_sessions, *gridfs_sessions, *watch_sessions, *bulk_sessions],
            session_commands.SUITE: command_sessions,
            session_catalog.SUITE: catalog_sessions,
            session_namespaces.SUITE: namespace_sessions,
            session_atomic.SUITE: atomic_sessions,
            session_gridfs.SUITE: gridfs_sessions,
            session_watch.SUITE: watch_sessions,
            session_bulk.SUITE: bulk_sessions,
            client_lifetime.SUITE: direct_clients,
            client_errors.SUITE: error_clients,
            "transactions": txn + txn_clients + commit_examples + txn_write_examples + txn_fault_cases,
            "sample-plans": sample_transactions + sample_clients,
            "transaction-faults": txn_fault_cases,
            "transaction-catalog": catalog_wire + catalog_transactions,
            "concern-errors": [map_reduce.increment(), *concern_failures],
            "write-retries": published_writes,
            "backpressure": overload_programs,
            "transaction-overload": txn_overload,
            "commit-programs": commit_examples,
            "transaction-writes": txn_write_examples,
            "session-store": store_wire + store_limits + store_clients + [store_restart],
            "retry": retry_wire + retry_clients,
            "snapshot": snapshot_wire + snapshot_clients + snapshot_examples + snapshot_failures,
            "snapshot-programs": snapshot_examples,
            "snapshot-errors": snapshot_failures,
            "causal": causal_wire + causal_clients + causal_examples,
            "causal-programs": causal_examples,
            "streams": events + event_clients,
            "stream-positions": [rs[0], *position_clients],
            stream_deferred.SUITE: [rs[0], *deferred_streams],
            aggregate_stream.SUITE: [rs[0], *ordinary_streams],
            "stream-members": [voter_wire[0], *member_clients],
            "stream-routed": [routing.bootstrap(), *routed_streams],
            "stream-restart": restarts,
            "cross-rename": cross_db,
            "watch-programs": published_streams,
            "split-events": split_wire + split_clients,
            "image-expiry": expiration,
            "diagnostics": diagnostic + diag_clients,
            "profiling": profiler + profile_clients,
            **option_suites,
            "explain": explained + plan_clients,
            "metadata": [*meta, routed_metadata, *meta_clients],
            "capped": capped_wire + tail_clients + [capped_reopen],
            "tail": tail_wire + tail_clients,
            "reads": find_wire + find_clients,
            "projection": projections + projection_clients,
            "cursors": cursor_calls + tail_clients,
            "cursor-replies": [cursor_reply],
            "collation": collated + collated_clients + [collation_reopen],
            collation_runs.SUITE: numeric_runs + run_clients,
            linguistic_cases.SUITE: linguistic + linguistic_clients,
            collation_catalog.SUITE: locales + locale_clients,
            collated_indexes.SUITE: paired_indexes,
            "bulk-options": bulk_options + bulk_option_calls,
            "bulk-upserts": upsert_batches + upsert_calls,
            "bulk-sizes": size_calls,
            "bulk-counts": count_calls,
            "bulk-pages": [rs[0], *page_calls],
            "crud-prose": [rs[0], *prose],
            "crud-prose-faults": prose_faults,
            "bulk-faults": [p for p in native if getattr(p, "suite", None) == bulk_faults.SUITE],
            "stream-prose": [rs[0], routing.bootstrap(), voter_wire[0], *watches],
            "stream-recovery": watch_faults,
            "stream-router-faults": watch_router_faults,
            **retry_suites,
            server_retry_clocks.SUITE: [p for p in native if getattr(p, "suite", None) == server_retry_clocks.SUITE],
            "adaptive-retries": adaptive_prose.validate(sources.rows("adaptive_prose"),
                                                       [p for p in native if adaptive_retries.selected(p)], rules),
            "bulk-handles": handle_calls,
            "generated-ids": generated_calls,
            "insert-validation": insert_validation,
            "name-validation": name_checks,
            "namespace-errors": namespace_wire + namespace_client,
            "namespace-router": [routing.bootstrap(), *namespace_routed, *namespace_routed_client],
            "insert-faults": [p for p in native if getattr(p, "suite", None) == insert_details.SUITE],
            "collection-bulk": collection_batches,
            "published-bulk": published_batches,
            "published-reads": published_reads,
            "stored-keys": key_cases,
            "identifier-fields": identifiers,
            "published-updates": published_updates,
            "bulk-errors": failed_bulks + failed_clients,
            "merge-collision": [collision_wire, collision_client],
            "silent-hints": hinted_silent,
            "preferred-outputs": preferred,
            "crud-programs": promoted,
            crud_pairs.SUITE: argument_wire + crud_contrasts,
            "api-programs": api_published,
            "api-ping": api_pings,
            api_uri.SUITE: api_connections,
            handshake_env.SUITE: environments,
            "handshake-agents": agents,
            "apm": command_callbacks,
            "monitored-reads": observed_reads,
            "monitored-writes": observed_writes,
            "monitored-batches": observed_batches,
            "command-logs": logged_commands,
            log_limits.SUITE: limits,
            "discovery-logs": discovery_messages,
            discovery_callbacks.SUITE: discovery_calls,
            "selection-logs": selection_messages,
            "ordinary-connection": balance_probes + ordinary_clients,
            "topology-events": topology_callbacks,
            topology_snapshots.SUITE: topology_copies,
            "heartbeat-modes": heartbeat_callbacks,
            "topology-logs": topology_messages,
            "monitor-recovery": monitor_recoveries,
            pool_settings.SUITE: pool_profiles,
            socket_timeouts.SUITE: socket_profiles,
            "primary-change": elections,
            "runner-programs": runner_programs,
            "distinct-priming": [routed_txn.bootstrap(), *prepared_distinct],
            "runner-crud": runner_crud_plans,
            "bulk-api": handle_calls + collection_batches,
            "output": outputs + output_levels + output_clients + [output_reopen],
            "merge": merged + output_levels + merge_clients,
            "crud-options": crud_wire + crud_clients,
            "date-updates": dated + [empty_changes] + date_clients,
            "write-paths": write_paths + write_path_clients,
            "index-options": index_cases + [create_quorum, index_reopen] + catalog_clients,
            collection_api.SUITE: direct_collections,
            "index-conditions": filtered + index_restarts + filtered_clients,
            "views": views + [view_reopen] + view_clients,
            "facet": facets + facet_clients,
            "buckets": buckets + bucket_clients,
            "array-expressions": array_exprs + array_clients,
            **focused,
            "bson-decimal": [decimal_wire, *decimal_raw_inputs, *decimal_clients, decimal_restart],
            "bitwise": bit_filters + bit_expressions + bit_clients,
            "windows": window_stages + window_clients,
            operator_trials.SUITE: constraints + constraint_clients,
            distinct_cases.SUITE: distinct_wire + distinct_clients,
            covered_paths.SUITE: cover_wire + cover_clients,
            compound_unique.SUITE: tuple_wire + tuple_clients,
            element_cases.SUITE: element_wire + element_clients,
            calendar_grids.SUITE: calendar_wire + calendar_clients,
            date_readings.SUITE: [p for p in (*constraints, *constraint_clients) if date_readings.selected(p)],
            find_constraints.SUITE: [p for p in (*constraints, *constraint_clients)
                                     if p.name.removeprefix("driver-").startswith(find_constraints.PREFIX)],
            pipeline_constraints.SUITE: [p for p in (*constraints, *constraint_clients)
                                         if p.name.removeprefix("driver-").startswith(pipeline_constraints.PREFIX)],
            "joins": joins + join_clients,
            "settings": runtime + resets,
            "all": plans + clients + storage}


def compile_plans(suite="wire"):
    # Reuse immutable inputs only within this invocation. The runner checks
    # the contract fingerprint again before publishing a verdict.
    if suite == "core-v1":
        import core_v1
        return core_v1.select(_suites())
    return _suites()[suite]


def mandatory_reviews(plans, registry):
    active = {key for plan in plans for step in plan.steps for key in step.rules}
    return {key: registry[key]["mandatoryReview"] for key in sorted(active) if "mandatoryReview" in registry[key]}


def coverage(details=False, command=None):
    import declaration_coverage
    import option_evidence
    import prerequisites
    import review_ledger
    # Separately selected replica fixtures still observe public commands.
    # Keep their startup and control commands out of the usage counts.
    plans = compile_plans("all") + [p for suite in PRIVATE_SUITES for p in compile_plans(suite)]
    field_stats, entries = ledger.options(plans, command)
    reserved = prerequisites.describe(entries)
    if command is not None or details:
        declarations = declaration_coverage.crosswalk(plans, entries, handles=handles, include_generic=command is None)
    if command is not None:
        if command in entries:
            entries[command]["optionEvidence"] = option_evidence.planned(entries, plans)
        return entries
    operators = ledger.operator_sources(rulebook())
    steps = [step for plan in plans for step in plan.steps]
    usage = Counter(step.command for step in steps if "api" not in step.request
                    and step.command != prepared.SETUP
                    and type(step) not in (shard_analysis.Analyze, legacy_hello.Greeting))
    getters = {name for step in steps if "api" in step.request for name in apm.getters(step)}
    called = {step.request["api"] for step in steps if "api" in step.request}
    apis = sorted((called - crypt_commands.CONTEXTS) | getters)
    ids = Counter(key for step in steps for key in step.rules)
    reviews = Counter(step.review.rule for step in steps if getattr(step, "review", None))
    registry = rulebook()
    commands = [row for row in sources.rows("commands") if not row["removed"]]
    result = {"specSHA256": contract_id(), "inventory": sources.summary(), "fieldLedger": field_stats,
              "prerequisites": reserved,
              "driverModel": driver_cases(registry),
              "driverSources": driver_scope.summarize(sources.rows("driver_scope"), registry),
              "driverReview": driver_review.counts(driver_review.load(registry)),
              "crudSurface": crud_declarations.summarize(sources.rows("crud_declarations"),
                                                         sources.rows("crud_bindings"), sources.rows("crud_programs"),
                                                         [p for p in compile_plans(crud_pairs.SUITE)
                                                          if p.name.startswith("driver-")]),
              "driverLocal": local_inventory(registry),
              "poolEvents": {p.name: p.profile for p in compile_plans("pool-events")},
              "poolFaults": {p.name: p.profile for p in compile_plans(pool_faults.SUITE)},
              "driverHelpers": {p.name: p.profile for p in compile_plans(driver_helpers.SUITE)},
              "authenticatedRetries": {p.name: p.profile for p in compile_plans(auth_retries.SUITE)},
              "authMonitoring": {p.name: p.profile for p in compile_plans(auth_monitor.SUITE)},
              "balancedPools": {p.name: p.profile for p in compile_plans(lb_programs.SUITE)},
              "testCommands": {p.name: p.profile for p in compile_plans(fail_points.SUITE)},
              "serverFaults": {p.name: p.profile for p in compile_plans(server_faults.SUITE)
                               if type(p) is server_faults.Native},
              "routerFaults": {p.name: p.profile for p in compile_plans(server_routers.SUITE)
                               if type(p) is server_faults.Native},
              "discoveryFaults": {p.name: p.profile for p in compile_plans(server_discovery.SUITE)},
              "deploymentHistories": dict(Counter(plan.profile for plan in plans)),
              "operatorPagesCited": sum(bool(ids) for ids in operators.values()),
              "mandatoryReviews": mandatory_reviews(plans, registry),
              "reviewLedger": review_ledger.audit(registry),
              "sourceReviews": {key: {"witnesses": n, "reason": registry[key]["sourceReview"]}
                                for key, n in reviews.items() if "sourceReview" in registry[key]},
              "publishedChecks": {key: {"witnesses": n, "against": registry[key]["publishedAgainst"]}
                                  for key, n in reviews.items() if "publishedAgainst" in registry[key]},
              "generated": {"histories": len(plans), "steps": len(steps),
                            "shellCalls": sum(type(s) is shard_analysis.Analyze for s in steps),
                            "legacyHandshakes": sum(type(s) is legacy_hello.Greeting for s in steps),
                            "transactionPreparations": sum(s.command == prepared.SETUP for s in steps),
                            "ruleCount": len(ids), "partialCommands": sorted(usage),
                            "partialClientCalls": apis,
                            "linkedEncryptionCalls": sorted(called & crypt_commands.CONTEXTS),
                            "callbackGetters": sorted(getters),
                            "withoutHistory": len(commands) - len(usage)}}
    if details:
        result["declarations"] = declarations
        result["matrix"] = matrix.collect(plans, entries, result["driverLocal"])
        result["optionEvidence"] = option_evidence.planned(entries, plans)
        result["inconsistencies"] = sources.rows("inconsistencies")
        result["operatorUsage"] = operator_usage.collect(plans, operators, registry)
        result["fields"] = entries
        result["operatorSources"] = operators
        result["driverOptionOccurrences"] = ledger.driver_options(plans)
        result["witnessesByRule"] = dict(sorted(ids.items()))
        result["commandsWithoutHistory"] = sorted(row["command"] for row in commands
                                                   if row["command"] not in usage)
    return result
