"""Read a reconciled reference audit against one immutable specification.

The index is downstream of reference_report. It cannot generate a history,
modify a verdict or make a failed position eligible for rule credit.
"""

import argparse
from collections import Counter, defaultdict
import hashlib
import io
import json
from pathlib import Path
import re
import subprocess
import tarfile


ROOT = Path(__file__).resolve().parents[3]
PREFIX = "spec/mongodb/8.0/"
BLOB = "https://github.com/makodb/mako/blob/"

# These are the baseline selections of the first audit that recorded
# call attribution. An additional suite can contribute its own positions.
MINIMUM = {
    "mongodb": set((
        "all failpoints server-faults router-faults discovery-faults pool-faults "
        "pool-events driver-helpers primary-catchup record-replication member-discovery "
        "initial-sync reshard-recovery retry-timeouts sync-chaining await-commit "
        "partition-source preset-resharding balanced-endpoints balanced-logging key-vault "
        "oidc-protocol queryable authenticated-retries authentication-monitoring "
        "balanced-pools"
    ).split()),
    "driver-model": set((
        "local driver-runtime log-settings uri-parser uri-release uri-settings "
        "socket-calls tls-streams bson-time library insert_many exhaust api metadata "
        "visibility log-redaction selection-outage heartbeat-outage concern-events "
        "implicit-reads count bulk-errors write-errors error-api grid-removal grid-status "
        "grid-write grid-reject silent-hints commit"
    ).split()),
}


def require(test, message):
    if not test:
        raise ValueError(message)


def revision_files(revision):
    """Use Git objects without checking out a branch or following archive links."""
    require(bool(re.fullmatch("[a-f0-9]{9,40}", revision)), "use the commit hash")
    commit = subprocess.check_output(
        ["git", "rev-parse", "--verify", revision + "^{commit}"], cwd=ROOT, text=True).strip()
    # Neither directory can match the root files or model modules read below.
    # Read only explicitly requested inventory files via assertion_evidence.
    skip = [":(exclude)" + PREFIX + name for name in ("inventory", "validation")]
    data = subprocess.check_output(["git", "archive", "--format=tar", commit, "--", PREFIX, *skip], cwd=ROOT)
    files = {}
    with tarfile.open(fileobj=io.BytesIO(data)) as archive:
        for member in archive:
            path = member.name.removeprefix(PREFIX)
            if re.fullmatch(r"[^/]+\.(?:json|sha256)|mongo80/[^/]+\.py", path):
                require(member.isfile() and path not in files, "invalid specification member")
                files[path] = archive.extractfile(member).read()
    return commit, files


def specification(files, report):
    digest = hashlib.sha256()
    for name, data in sorted(files.items()):
        digest.update(name.encode() + b"\0" + data + b"\0")
    require(digest.hexdigest() == report["specSHA256"], "contract digest mismatch")
    histories = files["histories.sha256"]
    require(hashlib.sha256(histories).hexdigest() == report["manifestSHA256"], "manifest digest mismatch")
    names = {line.split("  ", 1)[1] for line in histories.decode().splitlines()}
    require(len(names) == report["uniqueHistories"], "history inventory mismatch")
    registry = json.loads(files["rules.json"])
    rules = {row["id"]: row for row in registry}
    require(len(rules) == len(registry) == report["ruleEvidence"]["registered"], "rule inventory mismatch")
    ledger = json.loads(files["reviews.json"])
    decisions = {**ledger["decisions"], **ledger.get("supplemental", {}), **ledger.get("retained", {})}
    return names, rules, decisions


# Assign one review topic to a position even when the same failed
# comparison prevents credit for many unrelated obligations.
# Each title is paired with server or driver rules for the behavior.
# A position without a recognized rule stays visible in its own group.
TOPICS = (
    ("Read preference tag structure", "shared.preference_shape shared.tags_nonempty shared.tags_document "
     "shared.primary_wildcard shared.preference_extra"),
    ("Absent GridFS metadata", "client.grid_metadata_absent"),
    ("Transaction option diagnostics", "client.txn_local_read client.txn_local_write "
     "client.txn_local_preference client.txn_local_unack"),
    ("Server discovery from FUNCTION_NAME alone", "client.faas_function"),
    ("Updated cluster time on a live read retry", "client.fault_clock_refresh"),
    ("Repeated literal at sign in credentials", "client.uri_literal_rejection"),
    ("Invalid SRV service name", "client.uri_srv_service_warning"),
    ("Round trip time after disconnect", "client.rtt_disconnect"),
    ("Negative round trip sample", "client.rtt_negative"),
    ("Previous read error after failed reselection", "client.selection_read_previous"),
    ("Clocks on retryable reads", "client.retry_clock_refresh"),
    ("ObjectId process bytes after fork", "client.oid_fork"),
    ("Capped filter in collection name enumeration", "client.list_collections_capped"),
    ("Comments on listCollections continuation", "client.list_collections_pages"),
    ("Empty per-call read concern", "client.concern_reader"),
    ("Resetting inherited read concern", "client.concern_read_reset"),
    ("Consecutive preferred bucket intervals", "bucket.chain client.bucket_chain"),
    ("Canonical BSON and Extended JSON", "client.corpus_canonical"),
    ("Decimal128 parser byte counts", "client.decimal_length"),
    ("Noncanonical Decimal128 coefficient", "client.decimal_noncanonical"),
    ("Extended JSON parse errors", "client.corpus_parse_error"),
    ("Extended JSON query operators", "client.ejson_query"),
    ("Extended JSON number outside signed int64", "client.ejson_overflow"),
    ("Extended JSON nesting recommendations", "client.ejson_read_depth client.ejson_write_depth"),
    ("Other direct BSON conversions", "client.corpus_relaxed client.corpus_degenerate client.corpus_deprecated "
     "client.corpus_decode_error client.corpus_decimal_error"),
    ("Null array updates", "path.already_null client.null_clear"),
    ("Binary delete limit and subsequent state", "option.limit_binary"),
    ("Binary diagnostic options", "option.diagnostic_type client.diagnostic_pair"),
    ("Early resharding commit", "reshape.commit"),
    ("Early resharding abort", "reshape.abort"),
    ("Resharding after the clone timestamp", "reshape.ready reshape.abort_code"),
    ("Bulk write with an empty encryption schema", "option.bulk_schema"),
    ("Bulk write schema on a standalone", "option.bulk_unsupported"),
    ("Size of previously added bulk namespaces", "client.bulk_size"),
    ("Partial result before the next batch fails", "client.bulk_split_errors"),
    ("Local sampling plans", "sample.local_plan client.sample_local_plan"),
    ("Sampling plan", "sample.random_plan sample.scan_plan client.sample_plan"),
    ("Sampling from a view", "sample.view_scan client.sample_view_scan"),
    ("Fractional sample size", "sample.fraction client.sample_fraction"),
    ("Arithmetic query plan", "arithmetic.plan arithmetic.mode arithmetic.scan arithmetic.group"),
    ("Query statistics privileges", "client.stats_stage client.stats_admitted client.stats_forbidden"),
    ("Rounding at the limits of int32", "places.negative places.signed_edge client.arithmetic_round"),
    ("Directed rounding and decimal infinity", "directed.infinite directed.edge client.arithmetic_directed"),
    ("Discarded Decimal128 digits in numeric text", "convert.round_decimal client.round_decimal"),
    ("Preferred bucket boundaries", "bucket.series client.bucket_series"),
    ("Preferred bucket members at release tolerance", "bucket.precision client.bucket_precision"),
    ("Preferred bucket membership alone", "bucket.members client.bucket_members"),
    ("Integer-scaled preferred buckets", "bucket.scaled client.bucket_scaled"),
    ("R80 nominal neighbors", "bucket.neighbors client.bucket_neighbors"),
    ("Historical R80 additions", "bucket.r80_archive client.bucket_r80_archive"),
    ("Isolated R40 intervals", "bucket.r40_nominal client.bucket_r40_nominal"),
    ("Preferred intervals at two decimal scales", "bucket.decade client.bucket_decade"),
    ("Explicit null on a find document field", "declaration.find_omission client.find_documents"),
    ("Common metadata and generic argument types", "declaration.common_fields"),
    ("Empty role or database in a role revocation", "declaration.role_member client.role_members"),
    ("Type omitted from an unindexed field", "qe.missing_type client.schema_limits"),
    ("BSON query type and index metadata in the empty catalog",
     "qe.type_equality qe.catalog qe.type_unindexed qe.unindexed_list client.schema_types"),
    ("Type and immutability on a repeated greeting", "greeting.repeat_type"),
    ("Zero divisors", "modulus.zero modulus.edge client.arithmetic_zero"),
    ("Remainder with nonfinite operands", "modulus.special client.remainder_special"),
    ("Conditional remainder", "modulus.skipped modulus.chosen client.remainder_skipped client.remainder_chosen"),
    ("Percentiles at nonpositive maxima", "quantile.maximum client.quantile_maximum"),
    ("Existing first row in a densified partition", "gaps.occupied client.occupied"),
    ("Removable sum type", "window.removable_size client.removable_size"),
    ("Single-value deviation on the classic engine", "window.classic_zero"),
    ("Dates before the epoch", "date.pre_epoch client.pre_epoch date.parts_shift client.parts_shift"),
    ("ObjectId timestamps from 2038", "calendar.unsigned client.oid_unsigned"),
    ("Sunday week and weekday inputs", "date.parse_sunday date.input_week_label"),
    ("Date format directives", "date.directives client.directives"),
    ("Repeated time zone", "date.double_zone date.input_zone_controls client.input_zone_controls"),
    ("Zone argument before conversion fallbacks", "date.zone_precedence client.zone_precedence"),
    ("State after a second pipeline assignment", "write.assignment_preserved client.assignment_preserved"),
    ("Calendar year width", "date.layout_error date.input_year_controls client.input_year_controls"),
    ("Pool recovery entry counts", "client.fault_pool_monitor"),
    ("Time zone argument grammar", "calendar.zone_error calendar.z_option client.zone_arguments client.z_option"),
    ("Rounding result width", "places.round_width client.round_width"),
    ("Rounding at the leading digit", "places.round_leading client.round_leading"),
    ("Empty search at a code point boundary", "text.search_empty client.search_empty"),
    ("Empty replacement between Unicode characters", "text.replace_unicode client.replace_unicode"),
    ("Backup timeout type", "backup.field_type backup.syntax_type client.backup_type"),
    ("Backup and operation inventory option types", "backup.option_type client.backup_option"),
    ("Prepared transaction and syntax deadline", "backup.syntax_wait"),
    ("Prepared transaction and backup deadline", "backup.wait"),
    ("Prepared transaction and default acquisition interval", "backup.default_wait"),
    ("Hashed key selection", "chunk.clear_hashed"),
    ("Rotation comment in the log", "log.comment"),
    ("Binary rotation comment", "option.rotation_comment"),
    ("Draining a shard with the balancer paused", "owners.wait_balancer"),
    ("Router recovery counters", "route.recovered_count"),
    ("Range cleanup on the original shard", "dedicated.orphans"),
    ("Conflicting TLS option values", "client.uri_alias_conflict"),
    ("Lock request metadata at a router", "locks.parity"),
    ("Server version after a network failure", "client.sdam_network client.sdam_disconnect"),
    ("Stale primary diagnostics", "client.sdam_stale_primary"),
    ("Server availability and wire compatibility", "client.sdam_write client.sdam_read client.sdam_read_tagged"),
    ("Lookup commit decision and participant total", "enlist.decision"),
    ("Lookup participant counters", "enlist.counters"),
    ("First attempt to change background compaction", "maint.stop maint.restart maint.immediate_stop"),
    ("Strict API admission of movePrimary", "api.primary client.primary_move client.primary_read"),
    ("Primary after the strict API command", "api.unchanged"),
    ("Strict version one read fields", "api.unstable_read client.strict_read"),
    ("Strict version one write fields", "api.unstable_write api.strict_write client.strict_write"),
    ("Strict version one catalog fields", "api.unstable_catalog api.strict_catalog client.strict_catalog"),
    ("Strict version one encrypted fields",
     "api.unstable_schema api.schema_required api.strict_schema client.strict_schema"),
    ("Strict version one cursor fields", "api.unstable_more api.strict_more client.strict_cursor"),
    ("Matched API settings and exhausted cursors", "api.cursor_batches api.cursor_exhausted client.cursor_batches"),
    ("Stable read and listing options", "api.stable_read api.stable_listing api.stable_out client.stable_read"),
    ("Stable write options", "api.stable_write api.stable_bulk api.stable_images client.stable_write"),
    ("Stable catalog options", "api.stable_validator api.stable_views api.stable_collation client.stable_catalog"),
    ("Stable index changes", "api.stable_index api.stable_change api.stable_drop client.stable_index"),
    ("Stable storage options", "api.stable_series api.stable_clustered api.stable_capped api.capped_setup "
     "client.stable_storage client.explicit_capped"),
    ("Stable cursor options", "api.stable_explain api.stable_kill client.stable_cursor"),
    ("Stable stream options", "api.stable_stream api.stream_expanded api.more_limit client.stable_stream"),
    ("Stable hello options", "api.stable_hello api.stable_client_metadata api.stable_marker client.stable_hello"),
    ("Stable aggregation exchange", "api.exchange_external api.exchange_internal api.exchange_unstable "
     "client.stable_exchange"),
    ("Unused session reuse in the parent process", "client.session_fork_reuse client.session_fork_prune"),
    ("First ping on a pooled connection", "client.session_pool_clock client.session_pool_gossip"),
    ("Session support checked at creation", "client.session_support_start client.session_support_release"),
    ("Unused session identifiers", "client.session_pool_unused client.session_pool_discard"),
    ("Retryable write concern and the original error", "client.fault_retry_original client.fault_retry_unset"),
    ("Bulk result after a retryable concern", "client.fault_retry_bulk_concern client.fault_retry_bulk_unparsed"),
    ("Stable session selectors", "api.stable_session client.stable_session"),
    ("Stable transaction recovery", "api.stable_recovery client.stable_recovery client.stable_routed_fields"),
    ("Stable fields with restricted use", "api.stable_temporary api.stable_timestamp client.stable_temporary"),
    ("Stable shared arguments", "api.stable_arguments api.stable_clock api.stable_statement api.stable_concern "
     "client.stable_arguments"),
    ("Authentication error on checkout", "client.fault_auth_checkout"),
    ("Cursor checkout behind the load balancer", "client.fault_lb_cursor"),
    ("C cursor connection behind the load balancer",
     "client.balance_cursor client.balance_destroy client.balance_buffer client.balance_control "
     "client.balance_dropped client.balance_rejected client.balance_release client.balance_reconnect"),
    ("Load-balanced service generation", "client.fault_lb_generation"),
    ("Primary source with chaining disabled", "chain.ignored chain.recheck chain.donor_current chain.donor_ahead"),
    ("Selection of the primary as a sync source", "voter.sync_status"),
    ("Connection string parsing", "client.uri_exception_canonical client.uri_exception_negative "
                                  "client.uri_exception_eager client.uri_exception_dotted"),
    ("Socket accept deadline", "client.socket_accept_ms"),
    ("Ordered writes after the first error", "client.split_stop"),
    ("Exhaust request", "client.exhaust_flag"),
    ("Client metadata updates", "client.helper_metadata_initial client.helper_metadata_successive "
     "client.helper_metadata_duplicate client.helper_metadata_empty client.helper_metadata_pressure "
     "client.helper_metadata_alignment client.helper_metadata_delimiter"),
    ("Streamed heartbeats and round trips", "client.helper_heartbeat_period client.helper_heartbeat_rtt"),
    ("Background authentication deadlines", "client.fault_timeout_background client.fault_timeout_background_refresh"),
    ("Connection handshake timing", "client.fault_timeout_handshake_selection"),
    ("DNS resolution before URI option conflicts", "client.uri_dns_order"),
    ("Deadline without a selectable server", "client.timeout_no_server"),
    ("Tailable cursor deadline and collection type", "client.timeout_tail_block client.timeout_tail_ordinary"),
    ("KMS callback TLS and peer identity through CONNECT",
     "client.kmip_mutual_tls client.kmip_tls_reject client.kmip_http_tunnel client.kmip_https_tunnel "
     "client.kmip_closed"),
    ("KMS test provider resolution and missing fields",
     "client.kms_legacy_map client.kms_defer client.kms_defer_named client.kms_account client.kms_omission"),
    ("KMS TLS options and required diagnostics",
     "client.kms_tls_status client.kms_tls_secure client.kms_tls_required client.kms_tls_message "
     "client.kms_tls_allowlist"),
    ("Automatic analysis child arguments, retries and suppression",
     "client.analysis_spawn client.analysis_args_type client.analysis_integer_example client.analysis_bypass "
     "client.analysis_required client.analysis_retry client.analysis_selection"),
    ("Automatic ordered write batching and local schema diagnostics",
     "client.batch_automatic client.batch_single_write client.batch_bulk_budget client.batch_bulk_large_c "
     "client.batch_ordinary client.batch_local_schema client.batch_schema_warning"),
    ("Key rewrap version requirement", "client.vault_rewrap_version"),
    ("Local key vault deadlines", "client.timeout_vault_create client.timeout_vault_encrypt client.timeout_vault_decrypt"),
    ("Human OIDC options in connection strings", "client.oidc_human_uri client.oidc_srv_uri"),
    ("Tracing and query text settings", "client.trace_off client.trace_on client.trace_registered "
     "client.trace_explicit client.trace_omitted client.trace_payload"),
    ("Cursor operation spans", "client.trace_cursor client.trace_command_cursor client.trace_siblings"),
    ("Traced cursor iteration", "client.span_cursor_gather client.span_cursor_driven client.span_cursor_finish "
     "client.span_cursor_command_ids client.span_cursor_operation_ids client.span_cursor_types client.span_cursor_close "
     "client.span_cursor_sent client.span_cursor_sent_type client.span_cursor_error"),
    ("Catalog cursor deadlines", "client.deadline_index_default client.deadline_index_lifetime "
     "client.deadline_index_iteration client.deadline_index_buffered client.deadline_index_missing "
     "client.deadline_collection_default client.deadline_collection_lifetime client.deadline_collection_iteration "
     "client.deadline_collection_buffered client.deadline_collection_missing"),
    ("Catalog cursor cleanup", "client.deadline_index_close client.deadline_index_override "
     "client.deadline_index_implicit client.deadline_index_bound client.deadline_collection_close "
     "client.deadline_collection_override client.deadline_collection_implicit client.deadline_collection_bound"),
    ("Read retry budgets", "client.deadline_databases_baseline client.deadline_databases_again "
     "client.deadline_names_baseline client.deadline_names_again client.deadline_collections_baseline "
     "client.deadline_collections_again client.deadline_indexes_baseline client.deadline_indexes_again "
     "client.deadline_find_baseline client.deadline_find_again"),
    ("Database enumeration budgets", "client.deadline_databases_timeout client.deadline_databases_infinite "
     "client.deadline_names_timeout client.deadline_names_infinite client.deadline_databases_no_retry "
     "client.deadline_names_no_retry client.deadline_names_zero client.deadline_databases_zero "
     "client.deadline_names_socket client.deadline_names_socket_once client.deadline_databases_socket "
     "client.deadline_databases_socket_once"),
    ("Operation timeout inheritance", "client.budget_unset client.budget_deprecated client.budget_extend "
     "client.budget_wide client.budget_inherit_client client.budget_inherit_database client.budget_inherit_collection "
     "client.budget_inherit_operation client.budget_negative_client client.budget_negative_database "
     "client.budget_negative_collection client.budget_negative_operation client.budget_zero_client "
     "client.budget_zero_database client.budget_zero_collection client.budget_zero_operation"),
    ("Output cursor timeout modes", "client.budget_out_iterate client.budget_merge_iterate "
     "client.budget_out_lifetime client.budget_merge_lifetime"),
    ("Server command time range", "option.time_allowed option.time_negative option.time_wide "
     "option.time_invalid client.time_limit"),
    ("Transaction session defaults and callback budgets", "client.session_budget_commit_client client.session_budget_commit_session "
     "client.session_budget_commit_operation client.session_budget_abort_client "
     "client.session_budget_abort_session client.session_budget_abort_operation "
     "client.session_budget_end_client client.session_budget_end_session "
     "client.session_budget_end_operation client.session_budget_callback_client "
     "client.session_budget_callback_client_zero client.session_budget_callback_client_finite "
     "client.session_budget_callback_session client.session_budget_callback_session_zero "
     "client.session_budget_callback_session_finite client.session_budget_callback_operation "
     "client.session_budget_callback_operation_zero "
     "client.session_budget_callback_operation_finite"),
    ("Transaction callback write after a pause", "client.session_budget_update_client "
     "client.session_budget_update_session client.session_budget_update_operation"),
    ("Retry deadline exhaustion", "client.retry_budget_find_baseline client.retry_budget_find_success "
     "client.retry_budget_find_zero client.retry_budget_find_timeout "
     "client.retry_budget_find_disabled client.retry_budget_find_permanent "
     "client.retry_budget_insert_baseline client.retry_budget_insert_success "
     "client.retry_budget_insert_zero client.retry_budget_insert_timeout "
     "client.retry_budget_insert_disabled client.retry_budget_insert_permanent "
     "client.retry_budget_insert_duplicate"),
    ("Pool queue order and time limits",
     "client.pool_queue_legacy client.pool_queue_long client.pool_queue_short "
     "client.pool_queue_spent client.pool_queue_zero client.pool_queue_patient "
     "client.pool_queue_fifo client.pool_queue_middle client.pool_queue_edges"),
    ("Pool establishment and shutdown",
     "client.pool_lifetime_single client.pool_lifetime_default client.pool_lifetime_pair "
     "client.pool_lifetime_triple client.pool_lifetime_full client.pool_lifetime_idle "
     "client.pool_lifetime_one client.pool_lifetime_two client.pool_lifetime_socket_idle "
     "client.pool_lifetime_socket_one"),
    ("Repeated logical disposal and fresh sessions",
     "client.logical_end_python_unused client.logical_end_python_read "
     "client.logical_end_python_starting client.logical_end_python_active "
     "client.logical_end_python_commit client.logical_end_python_abort "
     "client.logical_end_python_abort_error client.logical_end_node_unused "
     "client.logical_end_node_read client.logical_end_node_starting "
     "client.logical_end_node_active client.logical_end_node_commit client.logical_end_node_abort "
     "client.logical_end_node_abort_error"),
    ("Independent heartbeat and RTT timeouts",
     "client.monitor_deadline_poll_unset client.monitor_deadline_poll_limited "
     "client.monitor_deadline_stream_unset client.monitor_deadline_stream_limited "
     "client.monitor_deadline_roundtrip_unset client.monitor_deadline_roundtrip_limited "
     "client.monitor_deadline_both_unset client.monitor_deadline_both_limited"),
    ("Socket deadlines and partial replies",
     "client.socket_clock_encoder client.socket_clock_written client.socket_clock_parts "
     "client.socket_clock_patient client.socket_clock_none client.socket_clock_plain"),
    ("Search index helpers on controlled failures",
     "client.search_helper_python_create client.search_helper_python_many "
     "client.search_helper_python_update client.search_helper_python_drop "
     "client.search_helper_python_drop_missing client.search_helper_python_all "
     "client.search_helper_python_named client.search_helper_python_list_missing "
     "client.search_helper_node_create client.search_helper_node_many "
     "client.search_helper_node_update client.search_helper_node_drop "
     "client.search_helper_node_drop_missing client.search_helper_node_all "
     "client.search_helper_node_named client.search_helper_node_list_missing"),
    ("Structured connection logs",
     "client.pool_log_default client.pool_log_options client.pool_log_zero client.pool_log_info "
     "client.pool_log_idle client.pool_log_stale client.pool_log_disconnect "
     "client.pool_log_timeout client.pool_log_zero_idle client.pool_log_zero_wait "
     "client.pool_log_zero_size client.pool_log_zero_minimum"),
    ("Published CMAP event schedules",
     "client.cmap_connection_must_have_id client.cmap_connection_must_order_ids "
     "client.cmap_checkin_destroy_closed client.cmap_checkin_destroy_stale "
     "client.cmap_checkin_make_available client.cmap_checkin client.cmap_checkout_connection "
     "client.cmap_checkout_custom_max_connecting_is_enforced client.cmap_checkout_error_closed "
     "client.cmap_checkout_max_connecting_is_enforced client.cmap_checkout_max_connecting_timeout "
     "client.cmap_checkout_min_pool_size_connection_max_connecting client.cmap_checkout_multiple "
     "client.cmap_checkout_no_idle client.cmap_checkout_no_stale "
     "client.cmap_checkout_returned_connection_max_connecting client.cmap_clear_clears_waitqueue "
     "client.cmap_clear_interrupting_pending_connections client.cmap_clear_min_size "
     "client.cmap_clear_paused client.cmap_clear_ready "
     "client.cmap_clear_schedule_run_interrupt_in_use_connections_false "
     "client.cmap_close_destroy_conns client.cmap_close client.cmap_create_max_size "
     "client.cmap_create_min_size_error client.cmap_create_min_size "
     "client.cmap_create_with_options client.cmap_create client.cmap_ready_ready "
     "client.cmap_ready client.cmap_wait_queue_fairness client.cmap_wait_queue_timeout"),
    ("Initial SRV host validation",
     "client.srv_validator_default client.srv_validator_other_default "
     "client.srv_validator_suffix client.srv_validator_suffix_wrong client.srv_validator_accept "
     "client.srv_validator_normalized client.srv_validator_external client.srv_validator_short "
     "client.srv_validator_reject client.srv_validator_wrap client.srv_validator_not_bool "
     "client.srv_validator_integer client.srv_validator_null client.srv_validator_both "
     "client.srv_validator_plain client.srv_validator_not_callable client.srv_validator_signature "
     "client.srv_validator_mixed"),
    ("Stateful SRV validation on private routers",
     "client.srv_rescan_allow client.srv_rescan_deny client.srv_rescan_exception "
     "client.srv_rescan_string client.srv_rescan_integer client.srv_rescan_null"),
    ("Error origin after a router retry",
     "client.retry_origin_read_disabled client.retry_origin_write_disabled "
     "client.retry_origin_read_unavailable client.retry_origin_write_unavailable "
     "client.retry_origin_read_second client.retry_origin_write_second "
     "client.retry_origin_write_first_empty client.retry_origin_write_second_empty "
     "client.retry_origin_write_both_empty"),
    ("Selection and checkout admission",
     "client.selection_waiters_1 client.selection_waiters_4 client.selection_waiters_12"),
    ("Pool continuity on rate limits",
     "client.establishment_plain client.establishment_tls"),
    ("Cooldown on a failed scanner",
     "client.scan_cooldown_rescan client.scan_cooldown_auto client.scan_cooldown_option "
     "client.scan_cooldown_pair"),
    ("Foreground monitoring under backpressure",
     "client.foreground_healthy client.foreground_overload client.foreground_retryable "
     "client.foreground_command client.foreground_closed"),
    ("Backoff values and bulk cursor retries",
     "client.overload_base_default client.overload_base_half client.overload_base_wide "
     "client.overload_base_zero client.overload_base_negative client.overload_base_slower "
     "client.overload_base_double client.overload_base_string client.overload_page_plain "
     "client.overload_page_once client.overload_page_twice client.overload_page_limit "
     "client.overload_page_off client.overload_page_busy client.overload_page_retry "
     "client.overload_page_normal"),
    ("Error labels before write dispatch",
     "client.prewrite_connect_disabled client.prewrite_connect_unavailable "
     "client.prewrite_connect_recover client.prewrite_queue_disabled "
     "client.prewrite_queue_unavailable client.prewrite_queue_recover"),
    ("TLS service names",
     "client.service_certificate_dns client.service_certificate_address "
     "client.service_certificate_mismatch"),
    ("Unknown reply sections",
     "client.reply_sections_ordinary client.reply_sections_unknown "
     "client.reply_sections_trailing"),
    ("Pre-test connection requirements",
     "client.pool_preparation_single client.pool_preparation_routers "
     "client.pool_preparation_timeout client.pool_preparation_omitted "
     "client.pool_preparation_zero"),
    ("Client and session ownership",
     "client.session_identity_lazy client.session_identity_connected "
     "client.session_identity_both"),
    ("Certificate chain and status reuse",
     "client.ocsp_path_good client.ocsp_path_revoked client.ocsp_path_unknown "
     "client.ocsp_path_intermediate"),
    ("Signed certificate status attachments",
     "client.ocsp_staple_current client.ocsp_staple_sibling client.ocsp_staple_expired "
     "client.ocsp_staple_future"),
    ("SCRAM authentication on new connections",
     "client.scram_reconnect_same_sha1 client.scram_reconnect_same_sha256 client.scram_reconnect_mechanisms "
     "client.scram_reconnect_rotate client.scram_reconnect_refresh"),
    ("OIDC test and Kubernetes file providers",
     "client.oidc_file_test client.oidc_file_test_c client.oidc_file_aks client.oidc_file_eks "
     "client.oidc_file_both client.oidc_file_both_c client.oidc_file_refresh"),
    ("Bulk write result cursor cleanup", "client.bulk_cleanup_control client.bulk_cleanup_failed"),
    ("Built-in OIDC providers with in-memory responses",
     "client.oidc_provider_test client.oidc_provider_both client.oidc_provider_azure "
     "client.oidc_provider_azure_user client.oidc_provider_gcp client.oidc_provider_azure_error "
     "client.oidc_provider_gcp_error client.oidc_provider_gcp_exception client.oidc_provider_azure_exception "
     "client.oidc_provider_azure_error_body client.oidc_provider_gcp_error_body "
     "client.oidc_provider_azure_exception_body client.oidc_provider_gcp_exception_body"),
    ("AWS exchange, region and source selection",
     "client.aws_initial client.aws_session client.aws_external client.aws_uri client.aws_uri_c "
     "client.aws_incomplete client.aws_region client.aws_host client.aws_nonce"),
    ("AWS refresh after rotation or rejection",
     "client.aws_dynamic client.aws_uncached client.aws_rejected"),
    ("Local TLS connectivity matrix for the Atlas SFP test plan",
     "client.proxy_anonymous client.proxy_scram client.proxy_x509 client.proxy_version "
     "client.proxy_zlib client.proxy_cleanup"),
    ("Trace exception types", "client.trace_network client.trace_server"),
    ("Trace error placement and redaction", "client.span_retry_clean client.span_retry_first "
     "client.span_server_code client.span_server_app client.span_server_record client.span_network_command "
     "client.span_network_app client.span_network_record client.span_sensitive"),
    ("Unified span expectations", "client.span_tree_default client.span_tree_disabled client.span_tree_enabled"),
    ("Find trace configuration and span fields", "client.span_default client.span_override client.span_context "
     "client.span_operation client.span_command client.span_endpoint client.span_document client.span_success "
     "client.span_kind client.span_transport client.span_omissions client.span_content"),
    ("Trace context when logging", "client.trace_retry client.trace_insert client.trace_selection "
     "client.trace_checkout client.trace_transaction client.trace_monitor"),
    ("Proxy client configuration and hello", "client.socks_hello client.socks_refused client.socks_methods"),
    ("Generic cursor command read preference", "client.command_cursor_nearest client.command_cursor_nearest_string"),
    ("DBRef database field present with null", "client.dbref_null_db"),
    ("Tailable cursor timing options", "client.timeout_tail_options"),
    ("Change stream deadlines", "client.timeout_stream_block client.timeout_stream_await client.timeout_stream_resume"),
    ("GridFS lifetime across idle time", "client.timeout_grid_lifetime"),
    ("GridFS stream timeouts", "client.timeout_grid_close client.timeout_grid_abort client.timeout_grid_read"),
    ("Session cleanup deadline and abort suppression", "client.timeout_end_session client.timeout_end_suppress"),
    ("Abort deadline after callback timeout", "client.timeout_callback_abort"),
    ("Multi-batch operation deadline", "client.timeout_insert_batches client.timeout_bulk_batches"),
    ("Heartbeat callback before connect", "client.helper_heartbeat_start"),
    ("Two-router selection under load", "client.helper_router_load"),
    ("PLAIN options outside a URI", "client.helper_plain_nul"),
    ("Driver helper cloud precedence", "client.helper_environment_priority"),
    ("Driver helper cloud metadata", "client.helper_environment"),
    ("Driver helper agent metadata", "client.helper_agent"),
    ("First-handshake agent metadata", "client.handshake_agent"),
    ("Google Cloud function environment", "client.handshake_function_name"),
    ("Late application name", "client.metadata_late"),
    ("Handshake metadata tuple", "client.metadata_tuple client.metadata_alignment"),
    ("Legacy write error domain", "client.legacy_write_error"),
    ("GridFS removal identifiers", "client.grid_multiple_ids"),
    ("GridFS close and flush", "client.grid_status_close client.grid_status_flush"),
    ("GridFS short writes", "client.grid_short_write"),
    ("GridFS rejection by the peer", "client.grid_peer_write"),
)


# Generic client assertions on a few histories check complete rows or an
# entire command failure. Attach the relevant server rule as context,
# without counting it as a second failed position.
CLIENT_CASES = (
    (r"write_path_(null_(slot|nested)|address_(empty|nested|slot))", "client.update", "path.already_null"),
    (r"place_lower", "client.aggregate", "places.negative"),
    (r"place_(ceil|floor)_(plus|minus)", "client.aggregate", "directed.infinite"),
    (r"date_input_sunday", "client.aggregate", "date.parse_sunday"),
    (r"date_input_incomplete_week(day)?", "client.aggregate", "date.input_week_label"),
    (r"constraint_(?:find_)?expression_dateFromString_(zero|zone)", "client.constraint", "date.double_zone"),
    (r"constraint_(?:find_)?expression_dateFromString_digits_year", "client.constraint", "date.layout_error"),
    (r"constraint_assignment_expression_dateFromString_(zero|zone)", "client.constraint_item", "date.double_zone"),
    (r"constraint_assignment_expression_dateFromString_digits_year", "client.constraint_item", "date.layout_error"),
    (r"indexOfCP_(end|zero|equal)", "client.aggregate", "text.search_empty"),
)


# The same status and configuration predicates appear in unrelated
# operations. Attribute a subsequent read or attempted change only to
# its own registered force history, on the wire or through the C driver.
FORCE_TOPICS = {
    "admin_type_config_force": ("Reconfiguration with binary force",
                                "option.admin_type topology.config topology.committed "
                                "topology.reconfigure client.admin_option"),
    "operation_type_stepdown_force": ("Stepdown with binary force",
                                      "option.operation_type option.member_state "
                                      "option.step_down client.step_option"),
}


def classify(history, obligations, rules):
    require(obligations and set(obligations) <= rules.keys(), "unknown position rule")
    context = set()
    if "option.write_state" in obligations or "client.option_pair" in obligations:
        # Include the fixed readbacks that check state after the command.
        contexts = {"write_type_delete_deletes_limit": "option.limit_binary",
                    "write_type_bulkWrite_nsInfo_encryptionInformation": "option.bulk_schema",
                    "write_boundary_standalone": "option.bulk_unsupported"}
        name = history.removeprefix("driver-")
        if name in contexts and contexts[name] in rules:
            context.add(contexts[name])
    if history.startswith("driver-"):
        for pattern, generic, related in CLIENT_CASES:
            if generic in obligations and re.fullmatch(pattern, history[7:]):
                require(related in rules, "unknown contextual rule")
                context.add(related)
    matches = []
    specific = FORCE_TOPICS.get(history.removeprefix("driver-"))
    for title, fields in ((*TOPICS, specific) if specific else TOPICS):
        associated = sorted(set(fields.split()).intersection(set(obligations) | context))
        if associated:
            matches.append((title, associated))
    # The complete and incomplete %U/%w examples are part of the
    # format matrix. Retain the underlying parser rule in the index.
    if (re.fullmatch(r"aggregate-date_directives_w_(incomplete|complete)_(field|literal)", history)
            and {title for title, _ in matches} == {"Sunday week and weekday inputs", "Date format directives"}):
        return "Date format directives", sorted({r for _, keys in matches for r in keys})
    require(len(matches) <= 1, "overlapping review topics")
    return matches[0] if matches else ("Needs classification", sorted(obligations))


def position(suite, failure, rules):
    name = failure["history"]
    site = {"history": name, "suite": suite["suite"]}
    if suite["target"] == "mongodb":
        obligations = failure["obligations"]
        site.update(channel="step", step=failure["step"], command=failure["command"],
                    profile=failure["profile"], outcome=failure["type"],
                    continued=failure.get("continued", False))
    else:
        obligations = failure["rules"]
        if "callMismatch" in failure:
            call = failure["callMismatch"]
            require("peerMismatch" not in failure and set(call["rules"]) <= set(obligations),
                    "conflicting private call")
            site.update(channel="call", step=call["step"], api=call["api"])
            obligations = call["rules"]
            other = failure.get("postFailure", {}).get("mismatch")
            if other:
                require(other["step"] > call["step"] and set(other["rules"]) <= set(failure["rules"]),
                        "unbound later failure")
                site["laterFailure"] = {k: other[k] for k in ("api", "step", "rules")}
            for key in ("blockedByMissingURI", "matchedAfterFailure", "unexaminedTail"):
                if key in failure:
                    site[key] = failure[key]
        elif "peerMismatch" in failure:
            peer = failure["peerMismatch"]
            site.update(channel="peer", phase=peer["phase"], prior=peer["prior"])
            if "peerCalls" in failure:
                item = failure["peerCalls"]
                require(set(item) == {"call", "matchedBefore", "matchedCleanup", "result", "refusedConnections"}
                        and set(item["call"]) == {"api", "step", "rules"}
                        and set(item["call"]["rules"]) <= set(obligations)
                        and all(type(item[k]) is int and item[k] >= 0
                                for k in ("matchedBefore", "matchedCleanup", "refusedConnections"))
                        and type(item["call"]["step"]) is int and item["call"]["step"] == item["matchedBefore"] + 1
                        and item["result"] in ("matched", "different", "invalidBSON"), "unbound private peer call")
                site["peerCalls"] = item
        else:
            site["channel"] = "program"
    context = []
    if "elapsedNS" in failure:
        # The reference report has already validated this against the frozen probe.
        # Only a measured short wait identifies which assertion on this step failed.
        # The ping is dispatched before the control wait. Its reply and
        # elapsed interval belong to position three in the frozen history.
        delays = {(3, "ping"): 500, (5, "insert"): 80}
        minimum = delays.get((site.get("step"), site.get("command")))
        elapsed = failure["elapsedNS"]
        require(name == "failpoint_delay" and site["suite"] == "failpoints" and site["channel"] == "step"
                and site["profile"] == "test-commands" and minimum is not None
                and site["continued"] is True and site["outcome"] == "violation"
                and "failpoint.block" in obligations and "failpoint.block" in rules
                and type(elapsed) is int and 0 <= elapsed < minimum * 1_000_000
                and "compactionBusy" not in failure, "unbound failpoint delay")
        site.update(elapsedNS=elapsed, minimumMS=minimum)
        title, _ = classify(name, obligations, rules)
        require(title == "Needs classification", "conflicting timed failure")
        return "Minimum wait for a blocked command", {
            **site, "rules": ["failpoint.block"], "positionRules": obligations}
    if "compactionBusy" in failure:
        changes = {7: "maint.stop", 8: "maint.restart", 9: "maint.immediate_stop"}
        require(name == "driver-maintenance_auto" and site["channel"] == "step"
                and site["profile"] == "standalone" and site["command"] == "autoCompact"
                and site["continued"] is True and site["outcome"] == "violation"
                and "client.maintenance" in obligations and type(site["step"]) is int
                and site["step"] in changes and type(failure["compactionBusy"]) is bool,
                "unbound first compaction attempt")
        site["compactionBusy"] = failure["compactionBusy"]
        context.append(changes[site["step"]])
    title, keys = classify(name, [*obligations, *context], rules)
    if context:
        keys = sorted(set(keys) | {"client.maintenance"})
    return title, {**site, "rules": keys, "positionRules": obligations}


def published(suite, failed, names, rules, decisions):
    """Cross-tabulate predicates on one reply. Failure on the primary step
    may concern a different field than the independent comparison.
    """
    checks = suite.get("publishedChecks", [])
    counts = suite["probes"]["publishedChecks"]
    require(len(checks) == counts["checked"] and sum(c["matched"] is True for c in checks) == counts["matched"],
            "independent comparison totals disagree")
    sites = set()
    pending = suite.get("uncheckedComparisons", [])
    interrupted = {(f["history"], f["step"]) for f in not_passed(suite)
                   if not f.get("continued") and not f.get("terminalReview")}
    require(type(pending) is list, "invalid unchecked comparisons")
    for number, probe in enumerate([*checks, *pending]):
        key, anchor = probe["rule"], probe["against"]
        loc = probe["history"], probe["step"]
        require(loc[0] in names and type(loc[1]) is int and loc[1] > 0 and loc not in sites,
                "invalid or duplicate comparison position")
        sites.add(loc)
        require(key in rules and anchor in rules and rules[key].get("publishedAgainst") == anchor,
                "independent comparison authority mismatch")
        record = key if anchor in decisions.get(key, {}).get("related", []) else anchor
        require(record in decisions and (record == key or key in decisions[anchor].get("related", [])),
                "unlinked source decision")
        if loc in failed:
            require(anchor in failed[loc], "independent comparison not bound to failed step")
        if number >= len(checks):
            require(set(probe) == {"history", "step", "rule", "against"} and loc in interrupted,
                    "unchecked comparison must belong to an interruption")
            yield key, record, dict(suite=suite["suite"], history=loc[0], step=loc[1])
            continue
        require(type(probe["matched"]) is bool, "missing comparison verdict")
        yield key, record, dict(suite=suite["suite"], history=loc[0], step=loc[1],
                                stepPassed=loc not in failed, matched=probe["matched"])


def failure_evidence(topics, comparisons, failed_steps):
    """Partition failed MongoDB steps by evidence on this exact response.

    A history may be selected more than once and may have independent
    comparisons on different commands. Never transfer a match between
    suites, commands, neighboring reads or private driver programs.
    """
    checks = {}
    for rule, group in comparisons.items():
        for item in group["sites"]:
            key = item["suite"], item["history"], item["step"]
            require(key not in checks, "duplicate independent response")
            checks[key] = rule, group["against"], item
    first = {}
    positions = {}
    for topic, entries in topics.items():
        for entry in entries:
            if entry["channel"] != "step":
                continue
            history = entry["suite"], entry["history"]
            step = entry["step"]
            key = *history, step
            require(key not in positions, "repeated failed step")
            first[history] = min(step, first.get(history, step))
            positions[key] = topic, entry
    require(len(positions) == failed_steps, "incomplete partition of failed steps")
    require({k for k in checks if not checks[k][2]["stepPassed"]} == set(positions).intersection(checks),
            "primary verdict inconsistent with failed steps")
    categories = ("secondMatched", "neitherMatched", "noComparison", "afterEarlierFailure")
    grouped = {topic: dict.fromkeys(categories, 0) for topic in topics}
    for (suite, history, step), (topic, entry) in positions.items():
        record = checks.get((suite, history, step))
        status = "noComparison"
        if record:
            rule, anchor, item = record
            require(anchor in entry["positionRules"], "wrong anchor for failed step")
            status = "secondMatched" if item["matched"] else "neitherMatched"
            entry["comparison"] = {"rule": rule, "matched": item["matched"]}
        grouped[topic][status] += 1
        earliest = first[suite, history]
        if earliest < step:
            entry["earlierFailure"] = earliest
            grouped[topic]["afterEarlierFailure"] += 1
    totals = {k: sum(row[k] for row in grouped.values()) for k in categories}
    require(sum(totals[k] for k in categories[:3]) == failed_steps
            and totals["afterEarlierFailure"] + len(first) == failed_steps, "unaccounted failed step")
    return {"byTopic": grouped, "totals": totals, "failingSelections": len(first)}


def split_failures(suite, names=None):
    """A deployment may fail to stop after every API call has a verdict."""
    steps, shutdowns = [], []
    for failure in suite["failures"]:
        if failure.get("type") != "shutdown":
            steps.append(failure)
            continue
        require(suite.get("target") == "mongodb" and suite.get("verdict") == "failed"
                and set(failure) == {"history", "profile", "step", "command", "type", "obligations"}
                and type(failure["step"]) is int and failure["step"] == 0
                and failure["command"] is None and failure["obligations"] == []
                and type(failure["history"]) is str and failure["history"]
                and (names is None or failure["history"] in names)
                and type(failure["profile"]) is str and re.fullmatch(r"[a-zA-Z0-9_-]+", failure["profile"]),
                "invalid deployment shutdown record")
        shutdowns.append({"suite": suite["suite"], "history": failure["history"], "profile": failure["profile"]})
    return steps, shutdowns


def shutdown_lines(index):
    for failure in index.get("shutdownFailures", []):
        yield (f"- Deployment shutdown failed in `{failure['suite']}` after "
               f"`{failure['history']}` on `{failure['profile']}`. This is separate from API steps.")


def not_passed(suite):
    """Include withheld positions in every projection that infers success by subtraction."""
    failed, _ = split_failures(suite)
    return [*failed, *suite.get("uncheckedPositions", [])]


def verify_unchecked(suite, names):
    """Require an explicit, contiguous suffix after a terminal failure in the same selection."""
    steps = suite["steps"]
    tail = suite.get("uncheckedPositions", [])
    require(type(tail) is list and type(steps["uncheckedAfterFailure"]) is int
            and steps["uncheckedAfterFailure"] == len(tail)
            and steps["passed"] + steps["failed"] + len(tail) == steps["total"]
            and steps["blocked"] == steps["unconfirmed"] == 0, "missing step verdict")
    if not tail:
        return
    stopped = {}
    for f in split_failures(suite, names)[0]:
        if not f.get("continued") and not f.get("terminalReview"):
            require(f["history"] not in stopped, "ambiguous stopped history")
            stopped[f["history"]] = (f["step"], f["profile"])
    observed = {(r["history"], r["step"]) for group in
                ("failures", "publishedExamples", "publishedChecks", "sourceReviews") for r in suite.get(group, [])}
    for row in tail:
        require(type(row) is dict and set(row) == {"history", "step", "profile", "command"}
                and type(row["history"]) is str and row["history"] in names and row["history"] in stopped
                and type(row["step"]) is int and type(row["command"]) is str and row["command"],
                "invalid unchecked location")
        name, n = row["history"], row["step"]
        require((name, n) not in observed and stopped[name] == (n - 1, row["profile"]),
                "unchecked suffix overlaps a result or lacks its predecessor")
        stopped[name] = n, row["profile"]


def collect(report, files):
    """Require an explicit accounting for every deployed position."""
    require(report["format"] == "mongodb-reference-audit-v1", "unknown reference report")
    names, rules, decisions = specification(files, report)
    topics, comparisons = defaultdict(list), {}
    groups, counts, examples, channels = set(), Counter(), Counter(), Counter()
    calls = Counter()
    shutdowns = []
    for suite in report["suites"]:
        target, selection = suite["target"], suite["suite"]
        require(target in ("mongodb", "driver-model") and (target, selection) not in groups,
                "unknown or repeated selection")
        groups.add((target, selection))
        require(not suite.get("blocked"), "blocked programs")
        deployment = target == "mongodb"
        missed, cleanup = split_failures(suite, names)
        shutdowns.extend(cleanup)
        if deployment:
            summary = suite["steps"]
            verify_unchecked(suite, names)
            if summary["uncheckedAfterFailure"]:
                counts.update(unchecked=summary["uncheckedAfterFailure"])
            require(summary["failed"] == len(missed), "failure count mismatch")
            counts.update(steps=summary["total"], failedSteps=summary["failed"])
            literal = suite.get("publishedExamples", [])
            measured = suite["probes"]["publishedExamples"]
            require(len(literal) == measured["checked"] and all(type(ex["matched"]) is bool for ex in literal)
                    and sum(ex["matched"] for ex in literal) == measured["matched"],
                    "literal example verdict mismatch")
            examples.update(suite["probes"]["publishedExamples"])
        else:
            require(suite["programs"] == suite["passed"] + suite["failed"]
                    and len(suite["failures"]) == suite["failed"], "private program count mismatch")
            counts.update(programs=suite["programs"], failedPrograms=suite["failed"])
            at = suite["calls"]
            total = sum(at[k] for k in ("matched", "failed", "uncheckedAfterFailure", "unattributed"))
            interrupted = at.get("peerInterrupted", 0)
            require(total + at.get("blockedByMissingURI", 0) + interrupted == at["total"], "call accounting mismatch")
            require(sum("peerCalls" in f and "peerMismatch" in f for f in suite["failures"]) == interrupted,
                    "missing private peer call")
            attributed = sum(("callMismatch" in f) + ("mismatch" in f.get("postFailure", {}))
                             for f in suite["failures"])
            require(attributed == at["failed"], "missing private call mismatch")
            calls.update(at)
        failed = {}
        for entry in missed:
            title, detail = position(suite, entry, rules)
            name = entry["history"]
            key = (name, entry["step"]) if deployment else name
            require(name in names and key not in failed, "invalid failure position")
            if deployment:
                require(type(entry["step"]) is int and entry["step"] > 0, "invalid step")
            failed[key] = detail["positionRules"]
            topics[title].append(detail)
            channels[detail["channel"]] += 1
        if deployment:
            for rule, decision, info in published(suite, failed, names, rules, decisions):
                group = comparisons.setdefault(rule, {"against": rules[rule]["publishedAgainst"],
                                                       "decision": decision, "sites": []})
                if "matched" in info:
                    group["sites"].append(info)
                else:
                    group.setdefault("unchecked", []).append(info)
    require(set(comparisons) == {key for key, r in rules.items() if "publishedAgainst" in r},
            "missing public requirement")
    expected = {(target, suite) for target, suites in MINIMUM.items() for suite in suites}
    if "client.bulk_cleanup_failed" in rules:
        expected.add(("driver-model", "bulk-cleanup"))
    if "client.uri_control_context" in rules:
        expected.add(("driver-model", "uri-controls"))
    for rule, key in (("client.vector_const_view", "bson-vectors"), ("client.bson_duplicates", "bson-prose"),
                      ("client.corpus_canonical", "bson-corpus"), ("client.uri_sentinel", "uri-prose"),
                      ("client.uri_disclosure", "uri-disclosure"), ("client.uri_typed_message", "uri-typed"),
                      ("client.uri_txt_precedence", "dns-txt"), ("client.uri_srv_domain", "dns-srv"),
                      ("client.uri_psl_optional", "dns-psl"), ("client.uri_dns_seeds", "dns-seeds"),
                      ("client.uri_dns_order", "dns-order"), ("client.uri_dns_poll", "dns-poll"),
                      ("client.uri_dns_public", "dns-public"),
                      ("client.handshake_unknown_mechanism", "handshake-mechanisms")):
        if rule in rules:
            expected.add(("driver-model", key))
    require(expected <= groups, "incomplete selection")
    sizes = report["ruleEvidence"]["channels"]
    require(len(comparisons) == sizes["probes"]["rules"]
            and sum(len(g["sites"]) + len(g.get("unchecked", []))
                    for g in comparisons.values()) == sizes["probes"]["planned"]
            and sum(t["matched"] for g in comparisons.values() for t in g["sites"]) == sizes["probes"]["passed"],
            "public coverage mismatch")
    require(examples["checked"] == sizes["examples"]["planned"] and examples["matched"] == sizes["examples"]["passed"],
            "literal example counts disagree")
    for name, group in comparisons.items():
        tally = Counter((s["stepPassed"], s["matched"]) for s in group["sites"])
        group.update(both=tally[True, True], stepOnly=tally[True, False],
                     publicOnly=tally[False, True], neither=tally[False, False])
    references = {r for cases in topics.values() for f in cases for r in f["rules"]}
    references.update(comparisons)
    references.update(x["against"] for x in comparisons.values())
    return {"contract": report["specSHA256"], "manifest": report["manifestSHA256"],
            "server": report["server"], "libmongoc": report["libmongoc"], "counts": dict(counts),
            "channels": dict(channels), "calls": dict(calls), "examples": dict(examples), "selectionCount": len(groups),
            "topics": dict(topics), "comparisons": comparisons,
            **({"shutdownFailures": shutdowns} if shutdowns else {}),
            "failureEvidence": failure_evidence(topics, comparisons, counts["failedSteps"]),
            "rules": {k: {"obligation": rules[k]["obligation"], "evidence": rules[k]["evidence"]}
                      for k in sorted(references)},
            "decisions": {g["decision"]: decisions[g["decision"]] for g in comparisons.values()}}


def markdown(index, commit, files):
    fence = chr(96)
    prefix = BLOB + commit + "/" + PREFIX
    locations = {}
    for num, line in enumerate(files["rules.json"].decode().splitlines(), 1):
        if line.startswith('  {"id":'):
            locations[json.loads(line.rstrip(","))["id"]] = num
    decisions = {line.split('"')[1]: num
                 for num, line in enumerate(files["reviews.json"].decode().splitlines(), 1)
                 if line.startswith('    "') and line.endswith('": {')}

    def link(key):
        return f"[{fence}{key}{fence}]({prefix}rules.json#L{locations[key]})"

    c, channels, calls = index["counts"], index["channels"], index["calls"]
    server, driver = index["server"], index["libmongoc"]
    partition = index["failureEvidence"]
    breakdown = partition["totals"]
    lines = [
        f"# Comparison index for MongoDB {server} and libmongoc {driver}", "",
        f"Commit {fence}{commit}{fence} covers {index['selectionCount']} selections.",
        f"The contract digest begins with {fence}{index['contract'][:16]}{fence}.",
        "Each link opens the clause with its source references at that revision.", "",
        f"- MongoDB passed {c['steps'] - c['failedSteps'] - c.get('unchecked', 0):,} of {c['steps']:,} steps.",
        *([f"  Interruptions left {c['unchecked']} subsequent steps unchecked."] if c.get("unchecked") else []),
        f"  All {c['failedSteps']} failed steps are counted separately, including",
        "  checks of later state after an earlier failure.",
        *shutdown_lines(index),
        f"- The private C driver passed {c['programs'] - c['failedPrograms']:,} of {c['programs']:,} programs.",
        f"  The first failure was attributed to a call in {channels.get('call', 0)} programs",
        f"  and to a peer interaction in {channels.get('peer', 0)} programs.",
        f"- Of {calls['total']:,} private calls, {calls['matched']:,} matched and {calls['failed']} failed.",
        *([f"  Peer rejections interrupted {calls['peerInterrupted']} calls."] if calls.get("peerInterrupted") else []),
        f"  Missing URI handles blocked {calls.get('blockedByMissingURI', 0)} calls,",
        f"  {calls['unattributed']} have no individual verdict and",
        f"  {calls['uncheckedAfterFailure']} were unchecked after an earlier discrepancy.",
        "", "## Failed steps and programs", "",
        "Each failed step or program appears once. Related clauses help trace",
        "a comparison to its source. A step with multiple checks can fail on",
        "one field while withholding credit from all of them. The counts",
        "cannot establish a root cause. The JSON index retains the original",
        "position rules alongside the related clauses.", "",
        f"Of the {c['failedSteps']} failed MongoDB steps, a second predicate matched on",
        f"{breakdown['secondMatched']} responses and neither predicate matched on {breakdown['neitherMatched']}.",
        f"The other {breakdown['noComparison']} steps had no second verdict. A second match",
        "preserves the primary failure and does not identify the cause.",
        f"Among these failures, {breakdown['afterEarlierFailure']} followed a previous failed",
        "step in the same selection and history. The later column overlaps",
        "the first three categories. Private programs are separate.", "",
        "| Review topic | MongoDB steps | Second matched | Neither | No comparison | Later | Private C programs | Related clauses |",
        "|---|---:|---:|---:|---:|---:|---:|---|",
    ]
    for label, entries in sorted(index["topics"].items(), key=lambda pair: (-len(pair[1]), pair[0])):
        keys = sorted({key for item in entries for key in item["rules"]})
        steps = sum(item["channel"] == "step" for item in entries)
        row = partition["byTopic"][label]
        lines.append(f"| {label} | {steps} | {row['secondMatched']} | {row['neitherMatched']} | "
                     f"{row['noComparison']} | {row['afterEarlierFailure']} | {len(entries) - steps} | "
                     f"{', '.join(map(link, keys))} |")
    probes = index["comparisons"]
    columns = ("both", "stepOnly", "publicOnly", "neither")
    total = [sum(row[k] for row in probes.values()) for k in columns]
    unchecked = [f"- {link(rule)} in `{row['suite']}` at `{row['history']}` step {row['step']}"
                 for rule, group in sorted(probes.items()) for row in group.get("unchecked", [])]
    e = index["examples"]
    lines.extend([
        "", "## Independent public requirements", "",
        f"Across {len(probes)} public rules, {total[0] + total[2]} of {sum(total)} comparisons matched.",
        *(["", "These scheduled comparisons have no verdict and are excluded from the table totals.", "",
           *unchecked, ""] if unchecked else []),
        f"Separately, {e['matched']} of {e['checked']} literal examples matched.",
        "Neither group adds steps. Each comparison below uses the response",
        "already checked by the primary step. A primary failure can concern",
        "a different field from the public requirement.", "",
        "| Result on the same response | Comparisons |", "|---|---:|",
        f"| Both matched | {total[0]} |",
        f"| Primary step alone matched | {total[1]} |",
        f"| Public requirement alone matched | {total[2]} |",
        f"| Neither matched | {total[3]} |", "",
        "Use the decision link for the interpretation of each pair. The",
        "primary clause is the anchor for the independent comparison.", "",
        "| Public rule | Primary clause | Both | Step only | Public only | Neither | Decision |",
        "|---|---|---:|---:|---:|---:|---|",
    ])
    for key, row in sorted(probes.items()):
        decision = row["decision"]
        url = prefix + "reviews.json#L" + str(decisions[decision])
        kind = index["decisions"][decision]["kind"]
        counts = " | ".join(str(row[c]) for c in columns)
        lines.append(f"| {link(key)} | {link(row['against'])} | {counts} | [{kind}]({url}) |")
    return "\n".join(lines) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description="Group source comparisons from a verified reference-report file.")
    parser.add_argument("audit", type=Path, help="reconciled audit JSON from reference-report")
    parser.add_argument("--revision", required=True, help="immutable Git commit hash containing the specification")
    parser.add_argument("--json", action="store_true", help="emit positions, source ranges and decisions as JSON")
    args = parser.parse_args(argv)
    try:
        commit, files = revision_files(args.revision)
        data = args.audit.read_bytes()
        index = collect(json.loads(data), files)
        index["auditSHA256"] = hashlib.sha256(data).hexdigest()
        index["revision"] = commit
        if args.json:
            print(json.dumps(index, indent=2, ensure_ascii=False, sort_keys=True))
        else:
            print(markdown(index, commit, files), end="")
    except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError, tarfile.TarError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
