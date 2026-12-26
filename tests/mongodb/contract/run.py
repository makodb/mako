"""One target, a precompiled plan and a verdict with no reusable replies."""

from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, nullcontext
from dataclasses import replace
from datetime import datetime, timezone
import json
from pathlib import Path
import select
import tempfile
import time
from typing import NamedTuple
import uuid

import contract
import contract_export
import assertion_difference
import certificate_target
import driver
import log_target
from mongo80 import query_logs
import map_observer
import pipe_target
import pool_observations
import reply_observations
import transaction_observations
from mongo80 import auth_monitor, auth_retries, external_pipes, member_discovery, range_cases, search_service
from mongo80 import balanced, balanced_logs, key_vault, lb_programs, oidc, queryable
from mongo80 import balanced_disconnect
from mongo80 import backup_barriers, command_directory, locks, wire_compression, write_path_cases
from mongo80 import admin_option_pairs, registration_option_pairs
from mongo80 import certificate_users, descriptions, exhaust, lifecycle, outage, owners, replica, rotation, shard_analysis
from mongo80 import await_commit, isolation_client, participant_lookup, partition_source, shard_admission
from mongo80 import ddl_backup
from mongo80 import required_api
from mongo80 import rotation_bson
from mongo80 import fail_points, pool_events, pool_faults, routed_txn, server_discovery, server_faults, server_routers
from mongo80 import driver_helpers, index_cleanup, retention, transfer_handoff, transfer_restart
from mongo80 import api_exclusions, cursor_outage_client, forced_stepdown, initial_sync, oplog
from mongo80 import session_preference
from mongo80 import named_concerns, reshard_recovery, retry_timeouts, routed_concerns, routed_isolation, shard_transactions
from mongo80 import maintenance, numeric_fold_cases, place_cases, session_store, stable_client, sync_chaining, voters
from mongo80 import monitored_interrupt, resharding_fields, router_cache, text_cases
from mongo80.client import ClientHistory, ComparedCall, PublishedCall
from mongo80.terms import Bind, InterruptCommit, ProcessExit, Step, Violation, check, fail, same_pattern
from sources import CACHE, C_DRIVER
import targets
import shell_client
import rust_observer
import shutdown_target
import voter_target
import transport
import wire


class Adapters(NamedTuple):
    driver: Path | None
    shell: Path | None = None
    rust: Path | None = None
    legacy: Path | None = None
    node: Path | None = None
    java: Path | None = None


def record(report):
    path = CACHE / "reports" / report["target"] / f"{uuid.uuid4().hex}.json"
    path.parent.mkdir(exist_ok=True, parents=True)
    with path.open("x") as f:
        json.dump(report, f, indent=2, sort_keys=True)
        f.write("\n")
    print(f"Report {path}", flush=True)
    return path


def selected(suite, case):
    plans = contract.compile_plans(suite)
    if case:
        plans = [h for h in plans if h.name == case]
    if not plans:
        raise ValueError(f"no such history {case}")
    if suite == member_discovery.SUITE and case and case != member_discovery.NAME:
        return [member_discovery.history(), *plans]
    if suite in (member_discovery.SUITE, initial_sync.SUITE, reshard_recovery.SUITE, retry_timeouts.SUITE,
                 ddl_backup.SUITE,
                 await_commit.SUITE, partition_source.SUITE, routed_isolation.SUITE):
        # Each has its own topology and initialization.
        return plans
    for model in (server_faults, server_routers):
        if (any(p.profile == model.PROFILE for p in plans)
                and (suite in ("core-v1", model.SUITE, server_discovery.SUITE, pool_faults.SUITE, driver_helpers.SUITE,
                               "retry-cmap", "transaction-pool", contract.selection_prose.SUITE,
                               contract.heartbeat_prose.SUITE, contract.timeout_transactions.SUITE,
                               contract.budget_sessions.SUITE,
                               contract.logical_end.SUITE,
                               contract.srv_rescans.SUITE,
                               contract.retry_origin.SUITE,
                               contract.scan_cooldown.SUITE,
                               contract.prewrite_labels.SUITE,
                               contract.pool_preparation.SUITE,
                               contract.retry_budget.SUITE,
                               contract.timeout_gridfs.SUITE, contract.timeout_streams.SUITE,
                               contract.timeout_tailable.SUITE, contract.timeout_vault.SUITE,
                               contract.trace_prose.SUITE, contract.generic_commands.SUITE,
                               contract.server_choice.SUITE, contract.lag_prose.SUITE,
                               *contract.catalog_enumeration.SUITES)
                     or any(type(p) is server_faults.Native for p in plans))
                and not any(p.name == model.INIT for p in plans)):
            plans = [model.bootstrap(), *plans]
    registrations = {certificate_users.setup_name(p.name) for p in plans if p.profile == replica.X509}
    missing = registrations.difference(p.name for p in plans)
    if missing:
        setups = [certificate_users.registration(scope) for scope, name in certificate_users.REGISTRATIONS.items()
                  if name in missing]
        plans = [*setups, *plans]
    if any(session_preference.routed(p) for p in plans) and not any(
            p.name == session_preference.INIT for p in plans):
        plans = [session_preference.bootstrap(), *plans]
    for profile, name in replica.SETUPS.items():
        if profile == replica.VOTERS and not any(
                p.profile == profile and p.name != session_preference.INIT and not session_preference.routed(p)
                for p in plans):
            continue
        if any(p.profile == profile for p in plans) and not any(p.name == name for p in plans):
            own = (replica.PRESET, replica.AUTH_REPLICA, *replica.VAULT_PROFILES, replica.QUERYABLE)
            origin = suite if profile in own else "wire"
            if profile == replica.BALANCED:
                origin = balanced.SUITE
            elif profile == replica.AUTH_BALANCED:
                origin = lb_programs.SUITE
            setup, = (p for p in contract.compile_plans(origin) if p.name == name)
            plans = [setup, *plans]
    return plans


def member_bindings(deployment):
    profile = deployment.profile
    if profile == replica.VOTERS:
        return deployment.bindings()
    if profile not in replica.SETUPS and profile not in (server_faults.PROFILE, server_routers.PROFILE):
        return {}
    env = {"member": f"localhost:{deployment.port}"}
    if profile in server_routers.ROUTED:
        env["configConnection"] = f"{replica.SET_NAME}/{env['member']}"
    if profile in replica.MULTI_SHARD:
        env[owners.HOST.name] = f"localhost:{deployment.data_port}"
        env[owners.ADDRESS.name] = f"{owners.SET}/{env[owners.HOST.name]}"
    return env


def example_site(plan, index, step):
    return {"history": plan.name, "step": index, "suite": step.suite, "path": step.path, "rule": step.example_rule}


def check_public_result(plan, index, step, actual, env, report, passed):
    # A failed API obligation always fails this history. An exact
    # published example has an additional, narrower predicate.
    check(step.expect, actual, env, "libmongoc")
    rules = step.rules
    if isinstance(step, ComparedCall):
        try:
            check(step.review.expect, actual, {}, "published")
            matched = True
        except Violation:
            matched = False
        report["sourceReviews"].append({"history": plan.name, "step": index,
                                        "rule": step.review.rule, "matched": matched})
    if type(step) is PublishedCall:
        try:
            check(step.example, actual, {}, "published")
            matched = True
        except Violation:
            matched = False
            rules = tuple(k for k in rules if k != step.example_rule)
        report["publishedExamples"].append({**example_site(plan, index, step), "matched": matched})
    passed.update(rules)


def check_vault_observation(target, plan, index, step, actual, env, report, passed):
    """Keep the independent predicate for a fully decoded, terminal C result."""
    try:
        check_public_result(plan, index, step, actual, env, report, passed)
        report["passedSteps"] += 1
    except Violation as error:
        if type(plan) is not key_vault.Program or type(step) is not ComparedCall or not terminal_review(plan, index):
            raise
        report["sourceReviews"].append({"history": plan.name, "step": index, "rule": step.review.rule,
                                        "matched": wire.comparison(step.review, actual)})
        record_failure(target, report["failures"], plan, index, step, error, terminal=True)


def example_verdict(plans, report):
    planned = [example_site(plan, i, step) for plan in plans for i, step in enumerate(plan.steps, 1)
               if type(step) is PublishedCall]
    if not planned and not report["publishedExamples"]:
        return None
    checked = [{k: v for k, v in result.items() if k != "matched"} for result in report["publishedExamples"]]
    if checked != planned:
        if not report["failures"] or any(site not in planned for site in checked):
            raise ValueError("missing or unexpected published example verdict")
        return "incomplete"
    return "matched" if all(result["matched"] for result in report["publishedExamples"]) else "different"


def check_cleanup(connection, deployment, plan, index, env):
    """Check the raw owner results. Keep the aggregate success comparison independent."""
    if plan not in (*index_cleanup.histories(), *index_cleanup.recovery()):
        raise ValueError("unregistered partial index cleanup")
    step = plan.steps[index - 1]
    if index_cleanup.DROP not in step.rules:
        raise ValueError("expected the single routed cleanup command")
    reply = wire.observe(connection, index, step, env)
    try:
        check(step.expect, reply, env)
    except Violation as error:
        try:
            check(fail(), reply, {})
        except Violation:
            raise error from None
        results = []
        targets = (deployment.port, deployment.data_port, deployment.router_port, deployment.router_port)
        for number, (read, port) in enumerate(zip(plan.steps[index:index+4], targets, strict=True), index + 1):
            if read.command not in ("listIndexes", "checkMetadataConsistency"):
                raise ValueError("expected a read-only cleanup diagnostic")
            try:
                with wire.connect(port) as observer:
                    wire.exchange(observer, number, read, dict(env))
            except Violation:
                results.append("failed")
            except (OSError, ValueError):
                results.append("unavailable")
            else:
                results.append("passed")
        detail = "catalog diagnostics (config, data, router, consistency) " + ", ".join(results)
        raise Violation(f"{error} (command error {reply.get('code')!r}), {detail}") from error
    try:
        check(step.review.expect, reply, {})
    except Violation:
        return False
    return True


def cursor_clients(plan, deployment):
    """Resume only after each preceding segment has passed its assertions."""
    contract.verify_cursor_outage(plan)
    ports = (deployment.port, deployment.router_port, deployment.data_port)
    if (deployment.profile != replica.SHARDS or len(set(ports)) != 3 or
            any(type(p) is not int or not 0 < p < 65536 for p in ports)):
        raise ValueError("cursor outage needs three distinct private endpoints")
    setup, flush, application = cursor_outage_client.segments(plan)
    yield deployment.router_port, setup
    yield deployment.data_port, flush
    if not cursor_outage_client.between_calls(application):
        deployment.transition_data(restore=False)
    yield deployment.router_port, application


def backup_worker_state(port):
    """One diagnostic sample while the same transaction is still prepared."""
    worker = backup_barriers.worker()
    try:
        with wire.connect(port) as monitor:
            reply = wire.observe(monitor, 1, worker, {})
        check(worker.expect, reply, {})
    except (OSError, Violation):
        return "waiting worker unconfirmed"
    return "one fsyncLockWorker still waiting for a lock"


def backup_deadline(plan, index, connection, port, env):
    """Use a second socket so even a stuck worker cannot strand a prepared write."""
    if (type(index) is not int or index != len(plan.steps)
            or not any(same_pattern(plan, p) for p in backup_barriers.deadlines())):
        raise ValueError("invalid terminal backup deadline")
    step = plan.steps[-1]
    baseline = backup_barriers.BASELINE in step.rules
    wait = 120 if baseline else 10
    with wire.connect(port) as peer:
        # Only the response observed before fixture teardown can earn
        # credit. Neither the abort nor releasing a late lock scores.
        try:
            started = time.monotonic_ns()
            wire.dispatch(peer, index, step, env)
            ready = bool(select.select([peer], [], [], wait)[0])
            elapsed = time.monotonic_ns() - started
            if ready:
                value = wire.completion(peer, index, step)
            else:
                # A missed reply alone cannot tell us what the server
                # is doing. This query has no retries or passing credit.
                status = backup_worker_state(port)
        finally:
            wire.exchange(connection, index + 1, backup_barriers.abort_local(), env)
        if not ready:
            value = wire.completion(peer, index, step)
        if value.get("ok") == 1:
            wire.exchange(connection, index + 2, locks.counts().steps[-1], env)
        if not ready:
            raise TimeoutError(f"no fsync reply within {wait} seconds while the transaction remained prepared. {status}")
        check(step.expect, value, env)
        # A prompt parsing error cannot establish the default wait.
        # Compare with the first readable byte, before aborting the fixture.
        if baseline and elapsed < (backup_barriers.DEFAULT - 1) * 1_000_000:
            raise Violation(f"fsync replied before its default interval after {elapsed} ns")


def sync_observation(plan, index):
    """A bounded read of a selection expected to converge on the primary."""
    if plan.name in (sync_chaining.DISABLED, *sync_chaining.PAUSED):
        return type(index) is int and index == len(plan.steps) and sync_chaining.disabled_case(plan)
    return (type(index) is int and 0 < index <= len(plan.steps)
            and plan.name == "voter_sync_primary" and "voter.sync_status" in plan.steps[index - 1].rules
            and plan.steps[index - 1].pending is not None and same_pattern(plan, voters.sync_primary()))


def terminal_review(plan, index):
    """Only a decoded final command or compared C call can carry this verdict."""
    if type(index) is not int or index <= 0 or index != len(plan.steps):
        return False
    step = plan.steps[-1]
    return type(step) in (Step, ComparedCall) and step.review is not None


def failed_call(target, plan, index, step, actual, report, error):
    from mongo80 import session_reuse
    terminal = terminal_review(plan, index)
    if (type(plan) not in (ClientHistory, server_faults.Native) and not session_reuse.independent(plan, index)
            and not contract.heartbeat_modes.independent(plan, index)
            and not (terminal and contract.registered_environment(plan))
            or not (terminal or independent_tail(plan, index))):
        raise error
    if isinstance(step, ComparedCall):
        report["sourceReviews"].append({"history": plan.name, "step": index, "rule": step.review.rule,
                                        "matched": wire.comparison(step.review, actual)})
    record_failure(target, report["failures"], plan, index, step, error, continued=not terminal, terminal=terminal)


def issued_resharding(plan, index):
    """A private decision whose next reply is from the earlier dispatch."""
    from mongo80 import admission, redistribution
    if type(index) is not int or not 0 < index < len(plan.steps):
        return False
    decision, original = plan.steps[index - 1:index + 1]
    if not (getattr(decision, "request", None) and getattr(original, "request", None)
            and decision.command in ("commitReshardCollection", "abortReshardCollection")
            and original.command == "reshardCollection" and getattr(original, "start_before", 0) > 1):
        return False
    if resharding_fields.issued(plan, index):
        return True
    if {"reshape.commit", "reshape.abort"}.isdisjoint(decision.rules):
        return False
    schedules = (*redistribution.schedules(), *redistribution.cloned(), *admission.campaigns())
    return any(plan.name == h.name and same_pattern(plan, h) for h in schedules)


def independent_tail(plan, index, *, sync_timeout=False, chaining=False):
    """Can the rest be checked after a fully decoded response failed its predicate?

    This is a property of the frozen schedule. No reply is an input to
    the next request. Never recover a socket, parsing or dispatch error.
    """
    if type(index) is not int or not 0 < index < len(plan.steps):
        return False
    if type(plan) is contract.heartbeat_modes.Monitor:
        return not sync_timeout and not chaining and contract.heartbeat_modes.independent(plan, index)
    if type(plan) is server_faults.Native:
        # The complete native batch was decoded before checking this step. The
        # disable uses the original baseline. The readback needs no call output.
        from mongo80 import retry_sequences, server_retry_clocks
        if plan.suite == server_retry_clocks.SUITE:
            return not sync_timeout and not chaining and server_retry_clocks.independent(plan, index)
        return (not sync_timeout and not chaining and index == 3 and plan.suite in retry_sequences.SUITES
                and any(p.name == plan.name and same_pattern(p, plan) for p in retry_sequences.histories()))
    if not sync_timeout and not chaining and plan.name.startswith("driver-txn_local_"):
        # State getters and subsequent statements use the existing session.
        # The rejected call produces no handle used by another request.
        from mongo80 import transaction_rejections
        return transaction_rejections.independent(plan, index)
    if not sync_timeout and not chaining and plan.name.startswith("driver-fork_session_"):
        from mongo80 import session_fork
        return session_fork.independent(plan, index)
    if not sync_timeout and not chaining and plan.name.startswith("driver-session_order_"):
        # Every id is compared with copies from the same adapter run. The
        # following getter references only the first two successful bindings.
        from mongo80 import session_reuse
        return session_reuse.independent(plan, index)
    if not sync_timeout and not chaining and plan.name.startswith("driver-bulk-count-"):
        from mongo80 import bulk_counts
        return index == 2 and bulk_counts.registered(plan)
    if not sync_timeout and not chaining and plan.name.startswith("driver-split-errors-"):
        from mongo80 import bulk_split_errors
        return bulk_split_errors.independent(plan, index)
    if not sync_timeout and not chaining and plan.name.startswith("driver-bulk-size-"):
        from mongo80 import bulk_sizes
        return bulk_sizes.independent(plan, index)
    if chaining:
        # These five checks parse no data from the rejected source sample.
        return not sync_timeout and index == len(plan.steps) - 5 and sync_chaining.disabled_case(plan)
    if sync_timeout:
        # Only the second convergence check leaves just one independent
        # read. Its socket and member identity belong to the primary.
        return index == len(plan.steps) - 1 and sync_observation(plan, index)
    step = plan.steps[index - 1]
    if "shared.seconds" in step.rules:
        from mongo80 import request_metadata
        return index > 1 and any(same_pattern(plan, p) for p in request_metadata.wire_staleness())
    if plan.profile == replica.BALANCED and type(plan) is ClientHistory:
        # A complete driver batch is already available. The failed
        # command, cursor teardown and readback feed no later requests.
        from mongo80 import balanced_cursor_faults as faults
        independent = {faults.DROP, faults.REJECT, faults.RELEASE, faults.RECOVER, "client.balance_destroy"}
        return (bool(independent.intersection(step.rules)) and faults.registered(plan))
    if plan.name == "greeting_typed_repeats":
        # The first hello binds the connection. All subsequent commands
        # have their complete input and create no new bindings.
        from mongo80 import hello_fields
        return index > 1 and same_pattern(plan, hello_fields.typed_repeats())
    if {"reshape.commit", "reshape.abort"}.intersection(step.rules):
        return issued_resharding(plan, index)
    from mongo80 import declared_shared
    if {declared_shared.METADATA, declared_shared.VERSION, declared_shared.PARTICIPANT}.intersection(step.rules):
        return declared_shared.independent(plan, index)
    base = plan.name.removeprefix("aggregate-").removeprefix("driver-")
    if base.startswith("date_directives_"):
        from mongo80 import date_directives
        return date_directives.independent(plan, index)
    if base.startswith("round_boundary_"):
        from mongo80 import round_boundaries
        return round_boundaries.independent(plan, index)
    if base.startswith("zone_argument_"):
        from mongo80 import zone_arguments
        return zone_arguments.independent(plan, index)
    if base.startswith("zone_precedence_"):
        from mongo80 import zone_precedence
        return zone_precedence.independent(plan, index)
    if base.startswith("calendar_input_"):
        from mongo80 import calendar_input
        return calendar_input.independent(plan, index)
    if plan.name.startswith(("driver-date_input_", "aggregate-parse_")) and getattr(step, "review", None):
        from mongo80 import date_input_cases
        if step.review.rule in ("date.week_invalid", "client.week_invalid"):
            return date_input_cases.independent(plan, index)
    if base.startswith("remainder_"):
        from mongo80 import remainder_cases
        return remainder_cases.independent(plan, index)
    if base.startswith("arithmetic_plan_"):
        from mongo80 import arithmetic_plans
        return arithmetic_plans.independent(plan, index)
    if getattr(getattr(step, "review", None), "rule", None) in ("calendar.signed_seconds", "client.oid_signed_seconds"):
        from mongo80 import objectid_seconds
        return objectid_seconds.independent(plan, index)
    if getattr(getattr(step, "review", None), "rule", None) == "date.signed_columns":
        from mongo80 import date_math_cases
        return date_math_cases.independent(plan, index)
    if base.startswith("epoch_parts_"):
        from mongo80 import epoch_controls
        return epoch_controls.independent(plan, index)
    if base.startswith("bucket_chain_"):
        from mongo80 import bucket_chains
        # Shared cuts are local to the facet result and never supply
        # arguments to the final read of the input collection.
        if index != 2 or step.command != "aggregate":
            return False
        driver = type(plan) is ClientHistory
        for grid in bucket_chains.grids():
            if base == bucket_chains.PREFIX + grid[0]:
                candidate = bucket_chains.trial(*grid, driver=driver)
                if driver:
                    candidate, = stable_client.ordinary([candidate])
                return same_pattern(plan, candidate)
        return False
    if base.startswith("bucket_decade_"):
        from mongo80 import scale_controls
        if index != 2 or step.command != "aggregate":
            return False
        driver = type(plan) is ClientHistory
        for label, name, cuts in scale_controls.windows():
            if base == label:
                candidate = scale_controls.trial(label, name, cuts, driver=driver)
                if driver:
                    candidate, = stable_client.ordinary([candidate])
                return same_pattern(plan, candidate)
        return False
    if base.startswith(("r80_table_", "r40_table_")):
        from mongo80 import renard_cases
        driver = type(plan) is ClientHistory
        if base.startswith(renard_cases.PREFIX):
            prefix, cases = renard_cases.PREFIX, renard_cases.candidates()
        else:
            prefix, cases = renard_cases.R40_PREFIX, renard_cases.r40()
        if index == 1 or step.command != "aggregate":
            return False
        for label, keys in cases:
            if base != prefix + label:
                continue
            candidate = renard_cases.trial(label, keys, driver=driver, prefix=prefix)
            if driver:
                candidate, = stable_client.ordinary([candidate])
            return same_pattern(plan, candidate)
        return False
    if base.startswith(("bucket_precision_", "bucket_members_", "bucket_scaled_", "bucket_neighbors_")):
        from mongo80 import bucket_cases
        client = type(plan) is ClientHistory
        histories = (bucket_cases.precision_histories if base.startswith("bucket_precision_")
                     else bucket_cases.control_histories)
        candidates = histories(driver=client)
        if client:
            candidates = stable_client.ordinary(candidates)
        return (step.command == "aggregate"
                and any(p.name == plan.name and same_pattern(p, plan) for p in candidates))
    if base.startswith(("preferred_", "renard_", "powers_")):
        from mongo80 import bucket_cases
        # Only these complete, read-only partitions have an independent
        # suffix of aggregates and a source read. Rebuild the frozen plan.
        client = type(plan) is ClientHistory
        if step.command != "aggregate" or base not in {n for n, _, _ in bucket_cases.preferred_sets()}:
            return False
        candidates = stable_client.ordinary(bucket_cases.clients()) if client else bucket_cases.histories()
        return any(p.name == plan.name and same_pattern(p, plan) for p in candidates)
    for cases in contract.API_OPTIONS:
        if plan.name.removeprefix("driver-").startswith(cases.PREFIX):
            candidates = cases.histories(driver=type(plan) is ClientHistory)
            return cases.independent(plan, index) and any(
                p.name == plan.name and same_pattern(p, plan) for p in candidates)
    for prefix, cases in contract.OPTION_TYPES.items():
        if not plan.name.removeprefix("driver-").startswith(prefix):
            continue
        # The fixed control and readbacks use no reply-derived inputs.
        driver = type(plan) is ClientHistory
        candidates = cases.histories(driver=driver)
        if driver:
            candidates = stable_client.ordinary(candidates)
        independent = getattr(cases, "independent", None)
        return (index > 1 and (independent is None or independent(plan, index))
                and any(p.name == plan.name and same_pattern(p, plan) for p in candidates))
    if plan.name.startswith("driver-monitor_router_"):
        from mongo80 import monitored_router
        return (step.command in (*monitored_router.TRIALS, monitored_router.CLEAN)
                and monitored_router.registered(plan))
    if plan.name.removeprefix("driver-").startswith("topology_repeat_primary_"):
        from mongo80 import monitored_replica
        return (step.command in monitored_replica.COMMANDS
                and same_pattern(plan, monitored_replica.history(driver=type(plan) is ClientHistory)))
    if plan.name == "driver-monitor_admin_strict":
        from mongo80 import monitored_admin
        return same_pattern(plan, monitored_admin.strict())
    if plan.name == "driver-random_size_fraction":
        from mongo80 import sampling_cases
        expected = next(stable_client.ordinary([sampling_cases.fraction_client()]))
        return "client.sample_fraction" in step.rules and same_pattern(plan, expected)
    if plan.name.removeprefix("driver-") == "shard_sample_merge":
        from mongo80 import shard_samples
        expected = (next(stable_client.ordinary([shard_samples.client()])) if type(plan) is ClientHistory
                    else shard_samples.history())
        return step.command == "explain" and same_pattern(plan, expected)
    if plan.name.startswith(("views_sample_wire_", "driver-views_sample_c_")):
        from mongo80 import sample_views
        plans = (stable_client.ordinary(sample_views.clients()) if type(plan) is ClientHistory
                 else sample_views.histories())
        return (step.command == "explain"
                and any(same_pattern(p, plan) for p in plans if p.name == plan.name))
    if plan.name.startswith(("transactions-plan_sample_", "driver-plan_sample_")):
        from mongo80 import sample_plans
        plans = (stable_client.ordinary(sample_plans.clients()) if type(plan) is ClientHistory
                 else sample_plans.histories())
        return (index == 2 and step.command == "explain"
                and any(same_pattern(p, plan) for p in plans if p.name == plan.name))
    if plan.name in ("aggregate-auto_array_order", "driver-auto_array_order"):
        from mongo80 import bucket_cases
        original = bucket_cases.array_comparison(driver=type(plan) is ClientHistory)
        if type(plan) is ClientHistory:
            original = next(stable_client.ordinary([original]))
        return index == 2 and step.command == "aggregate" and same_pattern(plan, original)
    if plan.name.startswith(("aggregate-decimal_cut_", "driver-decimal_cut_")):
        from mongo80 import conversion_cases
        client = type(plan) is ClientHistory
        originals = conversion_cases.decimal_comparisons(driver=client)
        if client:
            originals = stable_client.ordinary(originals)
        return index == 2 and step.command == "aggregate" and any(
            p.name == plan.name and same_pattern(p, plan) for p in originals)
    if plan.name in ("aggregate-numeric_spelling", "driver-numeric_spelling"):
        from mongo80 import conversion_cases
        original = conversion_cases.words_comparison(driver=type(plan) is ClientHistory)
        if type(plan) is ClientHistory:
            original = next(stable_client.ordinary([original]))
        return index == 2 and step.command == "aggregate" and same_pattern(plan, original)
    if plan.name.removeprefix("aggregate-") in text_cases.ENDPOINTS:
        return (index == 2 and step.command == "aggregate"
                and any(same_pattern(plan, text_cases.search_wire(name, rows, pipeline))
                        for name, rows, pipeline in text_cases.search_cases()
                        if plan.name == "aggregate-" + name))
    if plan.name in ("aggregate-replacement_unicode", "driver-replacement_unicode"):
        from mongo80 import text_transform_cases as cases
        original = (next(stable_client.ordinary([cases.boundary_client()]))
                    if type(plan) is ClientHistory else cases.boundary_raw())
        return index == 2 and step.command == "aggregate" and same_pattern(plan, original)
    if (index == len(plan.steps) - 1 and plan.steps[-1].command == "find"
            and plan.name.removeprefix("driver-").startswith("constraint_")):
        # The sole independent read neither consumes reply bindings nor
        # advances a cursor. Only recover the exact compiled pair.
        layer = "client" if type(plan) is ClientHistory else "wire"
        return same_pattern(plan, contract.constraint_plans(layer).get(plan.name))
    if plan.name == partition_source.NAME:
        # Restore the pair and verify a new all-member write under either read outcome.
        return "split.copied" in step.rules and same_pattern(plan, partition_source.history())
    if "backup.shard_counts" in step.rules:
        # The per-member probes address the same two processes regardless
        # of the router reply. No count or response handle drives a request.
        return same_pattern(plan, backup_barriers.distributed(counts=True))
    if "session.refresh_visible" in step.rules:
        # Neither observation binds a handle. The later marker, stored
        # listing and cleanup use only the previously verified sessions.
        return any(p.name == plan.name and same_pattern(plan, p) for p in session_store.unknowns())
    if step.command == "serverStatus" and {"enlist.counters", "enlist.decision"}.intersection(step.rules):
        # Only the baseline binds counters. A decoded later sample cannot
        # supply a recovery token, change the commit or select the reads.
        if any(type(t) is Bind for t in contract.handles(step.expect)):
            return False
        return any(same_pattern(plan, participant_lookup.routed(c)) for c in participant_lookup.CASES)
    if (index == len(plan.steps) - 1 and step.command == "update" and plan.steps[-1].command == "find"
            and plan.name.removeprefix("driver-").startswith(("write_path_address_", "write_path_null_"))):
        # A failed count leaves a final, independently addressed document
        # read. No result, handle or binding feeds the new request.
        canonical = (stable_client.ordinary(write_path_cases.clients())
                     if type(plan) is ClientHistory else write_path_cases.histories())
        return any(same_pattern(plan, p) for p in canonical if p.name == plan.name)
    if type(plan) is ClientHistory:
        # The adapter has already completed and decoded the full batch.
        # None of these requests consumes an earlier callback or result.
        if plan.name.startswith("driver-api_primary_"):
            from mongo80 import api_primary
            return api_primary.independent(plan, index)
        if plan.name.startswith(("driver-indexOfCP_", "driver-indexOfBytes_")) or plan.name == "driver-cp_slice_equivalence":
            return (index == 2 and step.command == "aggregate" and plan.steps[-1].command == "find"
                    and any(same_pattern(p, plan) for p in stable_client.ordinary(text_cases.clients())
                            if p.name == plan.name))
        if plan.name == "driver-maintenance_auto":
            return (index in (7, 8, 9) and step.command == "autoCompact"
                    and any(same_pattern(p, plan) for p in stable_client.ordinary(maintenance.clients())
                            if p.name == plan.name))
        if plan.name.startswith("driver-place_"):
            return (index == 2 and step.command == "aggregate"
                    and any(same_pattern(p, plan) for p in stable_client.ordinary(place_cases.clients())
                            if p.name == plan.name))
        return (type(step) is ComparedCall and step.review.rule == "client.promoted_size"
                and index == len(plan.steps) - 1
                and any(same_pattern(p, plan) for p in stable_client.ordinary(numeric_fold_cases.clients())
                        if p.name == plan.name))
    if getattr(step, "review", None) and step.review.rule == "window.promoted_size":
        # Check the public prediction on the same response, then read
        # the literal input namespace on a fresh request.
        source = numeric_fold_cases.controls if len(plan.steps) == 6 else numeric_fold_cases.histories
        return (index == len(plan.steps) - 1
                and any(same_pattern(p, plan) for p in source() if p.name == plan.name))
    if type(step) is fail_points.Probe and step.elapsed:
        # The timed reply was checked before a separate clock failure.
        return (plan.name == "failpoint_delay" and not step.dropped
                and any(same_pattern(p, plan) for p in fail_points.histories() if p.name == plan.name))
    if "owners.wait_balancer" in step.rules:
        from mongo80 import drain_last
        if plan.name == drain_last.ORDINARY:
            return same_pattern(plan, drain_last.last_chunk(False))
        return same_pattern(plan, owners.drain(paused=True))
    if plan.name.startswith(("mode_", "output_mode_", "rmode_", "output_rmode_")):
        # All post-write reads use literal namespace and key selectors.
        # Never proceed from a setup failure, mutable cursor or modified plan.
        if not (any("writeConcern" in s.request for s in plan.steps[:index])
                and all(s.command in ("find", "listIndexes") for s in plan.steps[index:])):
            return False
        family = routed_concerns if plan.profile == replica.SHARDS else named_concerns
        return any(same_pattern(plan, p) for p in family.histories() if p.name == plan.name)
    if "recover.manual" in step.rules:
        # Catalog and document reads refer only to the original source.
        # They remain valid after either answer to the cleanup request.
        return same_pattern(plan, reshard_recovery.history())
    if plan.name == "strict_primary":
        # The query has no reply-derived parameters. On two shards,
        # the same destination is valid from either possible owner.
        return index in (3, 4) and same_pattern(plan, api_exclusions.primary())
    if plan.profile in rotation.MODES:
        if {"log.preview", "log.diagnostic"}.intersection(step.rules):
            return any(p.name == plan.name and same_pattern(plan, p)
                       for p in (*rotation.diagnostics(), *rotation_bson.histories()))
        return ("log.comment" in step.rules and index == len(plan.steps) - 1
                and any(same_pattern(plan, p) for p in rotation.histories()))
    if "chunk.clear_hashed" in step.rules:
        # The whole-range clear is valid with or without the marker.
        return any(same_pattern(plan, p) for p in range_cases.histories() if p.name == plan.name)
    if "route.recovered_count" in step.rules:
        if plan.profile == replica.SHARDS:
            # A completed commit retry precedes the second sample. The
            # literal readbacks and original session ID need no counters.
            return (index > 1 and shard_transactions.RETRY in plan.steps[index - 2].rules
                    and any(same_pattern(plan, p) for p in shard_transactions.recovery() if p.name == plan.name))
        # The final endSessions uses the original logical session ID.
        return (index == len(plan.steps) - 1 and plan.steps[-1].command == "endSessions"
                and any(same_pattern(plan, p) for p in routed_txn.recoveries()))
    if plan.profile != "standalone" or step.command != "aggregate":
        return False
    if plan.name.startswith("aggregate-place_") and step.review:
        # The registered single projection has an independent read
        # of the original operands and no reply-dependent command.
        return (index == 2 and len(plan.steps) == 3 and plan.steps[-1].command == "find"
                and step.review.rule in ("places.overflow_type", "directed.returned_type")
                and any(same_pattern(p, plan) for p in place_cases.histories() if p.name == plan.name))
    if plan.name in ("aggregate-modulus_zero", "aggregate-modulus_decimal_zero"):
        # Each divisor is a literal in its own read-only pipeline. No
        # cursor, value or binding from a previous error feeds the next.
        return any(same_pattern(p, plan) for p in place_cases.histories() if p.name == plan.name)
    # Ordinary, ground, read-only aggregation followed by the original
    # data read. Keep an intervening sort/projection with its own predicate.
    if any(type(s) is not Step or s.flags or s.reopen_before or s.start_before
           or s.pending or s.review or s.expect is None for s in plan.steps):
        return False
    *queries, final = plan.steps[index - 1:]
    if len(queries) > 2:
        return False
    coll = step.request["aggregate"]
    db = step.request.get("$db")
    if (type(coll) is not str or type(db) is not str
            or not same_pattern(final.request, {"find": coll, "sort": {"_id": 1}, "$db": db})):
        return False
    for i, query in enumerate(queries):
        cmd = query.request
        if ("aggregate.read" not in query.rules or set(cmd) != {"aggregate", "pipeline", "cursor", "$db"}
                or cmd["aggregate"] != coll or cmd["$db"] != db or cmd["cursor"] != {}
                or type(cmd["pipeline"]) is not list or not cmd["pipeline"]):
            return False
        for stage in cmd["pipeline"]:
            if type(stage) is not dict or len(stage) != 1 or next(iter(stage)) not in (
                    "$sort", "$project", "$group", "$sample", "$densify", "$setWindowFields", "$match"):
                return False
            if i and next(iter(stage)) not in ("$sort", "$project"):
                return False
    return all(not list(contract.handles(value)) for s in (*queries, final) for value in (s.request, s.expect))


def record_failure(target, failures, plan, index, step, error, *, continued=False, terminal=False):
    # Never print or persist account payloads, even for malformed replies.
    sensitive = (plan.profile == oidc.PROFILE or plan.profile in replica.TLS
                 or getattr(plan, "suite", None) in (contract.oidc_human.SUITE, contract.oidc_files.SUITE,
                                                    contract.oidc_providers.SUITE,
                                                    contract.aws_conversation.SUITE,
                                                    contract.aws_refresh.SUITE)) or any(
        s.command in ("createUser", "updateUser", "usersInfo") for s in plan.steps)
    reason = "Account history failed (payload withheld)" if sensitive else str(error)[:600]
    if plan.profile in replica.VAULT_PROFILES:
        reason = "Key vault history failed (payload withheld)"
    if plan.profile == replica.QUERYABLE:
        reason = "Queryable encryption history failed (payload withheld)"
    if plan.profile == replica.AUTH_BALANCED:
        from balanced_target import LateClear
        if type(error) is LateClear:
            reason = "Expected pool clear before close. Observed close and checkout failure before pool clear."
    if plan.profile == replica.AUTH_SINGLE:
        from auth_monitor_target import ClosedBeforeClear
        if type(error) is ClosedBeforeClear:
            reason = "Expected checkout, pool clear, connection close. Observed checkout, connection close, pool clear."
    if getattr(plan, "suite", None) == contract.oidc_human.SUITE:
        from oidc_human_target import CreatedClient, UnconfirmedSetting
        if type(error) is CreatedClient:
            reason = "Client construction succeeded. No callback was observed and no find was attempted."
        elif type(error) is UnconfirmedSetting:
            reason = "Configuration failed without identifying the prohibited URI property."
    failure = {"profile": plan.profile, "history": plan.name, "step": index, "command": step.command,
               "obligations": list(step.rules), "reason": reason,
               "type": "violation" if isinstance(error, Violation) else "adapter-or-transport"}
    if isinstance(error, assertion_difference.IsolatedDifference):
        assertion_difference.failed_paths(plan, error.observation)
        failure["assertionMismatch"] = error.observation
    if isinstance(error, wire.SyncSourceTimeout):
        failure.update(type="sync-source-timeout", syncSourceWindow=error.window)
    if isinstance(error, wire.ChainingMismatch):
        failure.update(type="chaining-mismatch", observedSource=error.source)
    if isinstance(error, pool_observations.CounterMismatch):
        failure.update(type="pool-counter-mismatch", recoveryCounts=error.counts)
    if continued:
        failure["continued"] = True
    if terminal:
        failure["terminalReview"] = True
    failures.append(failure)
    print(f"{target} {plan.name} step {index} {step.command} {reason}", flush=True)


def disconnect_application(plan, step, connections, listener):
    if (type(step) is not balanced_disconnect.Disconnect or not any(s is step for s in plan.steps)
            or not any(same_pattern(plan, p) for p in balanced_disconnect.histories())):
        raise ValueError("invalid load balanced disconnect")
    key = (listener, step.drop_slot)
    if key not in connections or (listener, 1 - step.drop_slot) not in connections:
        raise ValueError("missing load balanced socket pair")
    connections.pop(key).close()


def connection_key(port, step):
    if isinstance(step, balanced.Socket):
        return port, step.slot
    if type(step) is retry_timeouts.Operation and step.slot:
        return port, step.slot
    return port


def verify_unfreeze(sent):
    # The server starts its timer on receipt. Require the unfreeze reply
    # within the smaller window starting before we sent the stepdown.
    if sent is None or not 0 <= time.monotonic() - sent < forced_stepdown.SECONDS:
        raise Violation("cannot establish early unfreeze during the forced stepdown")


def registration_inputs(plan, deployment):
    """Supply the owned, already registered replica set only to this exact C schedule."""
    original = next(stable_client.ordinary(registration_option_pairs.paired(driver=True)))
    if (not same_pattern(plan, original) or deployment.profile != replica.SHARDS
            or type(deployment.data_port) is not int or not 0 < deployment.data_port < 65536):
        raise ValueError("expected the private registered shard")
    address = member_bindings(deployment)[owners.ADDRESS.name]
    steps = []
    for step in plan.steps:
        if step.command == "addShard":
            cmd = {**step.request["command"], "addShard": address}
            step = replace(step, request={**step.request, "command": cmd})
        steps.append(step)
    return replace(plan, steps=tuple(steps))


def controls_disabled(plan, observations):
    """Each control client must acknowledge its own matching disable."""
    pairs = {}
    for step, actual in zip(plan.steps, observations, strict=True):
        if step.request.get("failPointControl"):
            key = step.request.get("clientSlot", 0)
            pairs.setdefault(key, []).append((step.request["command"], actual))
    if not pairs:
        raise ValueError("native program needs a bounded server control")
    safe = True
    for commands in pairs.values():
        # A paired timing experiment uses the same control client twice.
        # Require each interval to end before the next one starts.
        if len(commands) % 2:
            raise ValueError("incomplete server control interval")
        for (armed, _), (off, cleanup) in zip(commands[::2], commands[1::2], strict=True):
            if armed.get("mode") == "off" or off != server_faults.disable(armed):
                raise ValueError("cleanup must disable the installed point")
            safe = safe and (cleanup.get("success") is True and type(cleanup.get("reply")) is dict
                             and cleanup["reply"].get("ok") == 1)
    return safe


def execute(target, plans, deployment, report, adapter):
    passed = Counter(report.get("passingWitnesses", {}))
    failures = report["failures"]
    rescans = None
    for position, plan in enumerate(plans):
        if plan.profile != deployment.profile:
            raise ValueError(f"wrong deployment for {plan.name}")
        multi = plan.profile == replica.VOTERS
        env = member_bindings(deployment)
        routed = plan.profile in server_routers.ROUTED
        secure = plan.profile in replica.TLS
        logging = plan.profile in rotation.MODES
        step = plan.steps[0]
        index = 0
        safe_to_reuse = type(plan) is not server_faults.Native
        failure_count = len(failures)
        removed_early = False
        started = time.perf_counter()
        try:
            if logging:
                log_target.ready(deployment)
            if type(step) is fail_points.Probe:
                import failpoint_target
                with ExitStack() as sockets:
                    test = failpoint_target.Connections(sockets, deployment.port, plan)
                    for index, step in enumerate(plan.steps, 1):
                        try:
                            test.check(index, step)
                        except failpoint_target.EarlyReply as error:
                            if not independent_tail(plan, index):
                                raise
                            record_failure(target, failures, plan, index, step, error, continued=True)
                            failures[-1]["elapsedNS"] = error.elapsed_ns
                            continue
                        passed.update(step.rules)
                        report["passedSteps"] += 1
            elif type(plan) is driver_helpers.Program:
                import helper_target
                index = 1
                if multi:
                    if plan.suite not in MEMBER_OBSERVERS or not deployment.roles:
                        raise ValueError("member observation needs an elected voter group")
                    port = tuple(deployment.ports[deployment.roles[role]] for role in ("primary", "left"))
                else:
                    port = deployment.router_ports if plan.profile == server_routers.PROFILE else deployment.port
                tools = adapter if isinstance(adapter, Adapters) else Adapters(adapter)
                if plan.profile == replica.BALANCED:
                    port = deployment.balanced["multiple"]
                if plan.suite == contract.srv_rescans.SUITE:
                    import srv_rescan_target
                    if rescans is None:
                        rescans = srv_rescan_target.observe(deployment, plans[1:])
                    actual = rescans[plan.name]
                elif plan.suite == contract.ocsp_staples.SUITE:
                    import staple_target
                    actual = staple_target.observe(deployment, plan, tools.driver)
                elif plan.suite in (contract.ocsp_prose.SUITE, contract.ocsp_paths.SUITE):
                    import ocsp_target
                    actual = ocsp_target.observe(deployment, plan, tools.driver)
                elif plan.suite == contract.scram_prose.SUITE:
                    import scram_target
                    actual = scram_target.observe(deployment, plan, tools.driver)
                elif plan.suite == contract.foreground_checks.SUITE:
                    import foreground_target
                    actual = foreground_target.observe(deployment, plan, tools.driver)
                elif plan.suite == contract.service_certificates.SUITE:
                    import service_cert_target
                    actual = service_cert_target.observe(deployment, plan, tools.driver)
                elif plan.suite == contract.session_identities.SUITE:
                    import identity_target
                    actual = identity_target.observe(deployment, plan, tools.driver)
                elif plan.suite == contract.sfp_connectivity.SUITE:
                    import sfp_target
                    actual = sfp_target.observe(deployment, plan, tools.driver)
                elif plan.suite == contract.scram_reconnect.SUITE:
                    import reconnect_target
                    actual = reconnect_target.observe(deployment, plan, tools.driver)
                elif plan.suite == contract.background_auth.SUITE:
                    import background_auth_target
                    actual = background_auth_target.observe(deployment, plan, tools.driver)
                elif plan.suite == contract.secondary_seeds.SUITE:
                    import secondary_target
                    actual = secondary_target.observe(port, plan, tools.driver)
                else:
                    actual = helper_target.observe(port, plan, tools.rust, tools.legacy, tools.node, tools.java,
                                                   trust=deployment.trust if secure else None, adapter=tools.driver)
                if plan.suite == contract.timeout_vault.SUITE:
                    report["vaultDeadlines"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.server_choice.SUITE:
                    report["selectionSamples"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.pool_queue.SUITE:
                    report["poolQueue"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.pool_lifetime.SUITE:
                    report["poolLifetime"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.logical_end.SUITE:
                    report["sessionDisposal"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.monitor_deadlines.SUITE:
                    report["monitorLimits"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.socket_deadlines.SUITE:
                    report["socketClock"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.search_helpers.SUITE:
                    report["searchCalls"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.pool_logging.SUITE:
                    report["poolMessages"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.cmap_scripts.SUITE:
                    report["cmapPrograms"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.srv_validators.SUITE:
                    report["srvValidators"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.srv_rescans.SUITE:
                    report["srvRescans"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.retry_origin.SUITE:
                    report["retryOrigins"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.selection_waiters.SUITE:
                    report["selectionWaiters"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.establishment_limits.SUITE:
                    report["establishmentLimits"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.scan_cooldown.SUITE:
                    report["scanCooldown"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.foreground_checks.SUITE:
                    report["foregroundChecks"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.overload_options.SUITE:
                    report["overloadOptions"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.prewrite_labels.SUITE:
                    report["prewriteLabels"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.service_certificates.SUITE:
                    report["serviceCertificates"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.reply_sections.SUITE:
                    report["replySections"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.pool_preparation.SUITE:
                    report["poolPreparation"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.session_identities.SUITE:
                    report["sessionIdentities"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.ocsp_paths.SUITE:
                    report["ocspPaths"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.ocsp_staples.SUITE:
                    report["ocspStaples"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.scram_reconnect.SUITE:
                    report["scramReconnects"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.oidc_files.SUITE:
                    report["oidcFiles"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.oidc_providers.SUITE:
                    report["oidcProviders"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.aws_conversation.SUITE:
                    report["awsConversations"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.aws_refresh.SUITE:
                    report["awsRefresh"].append({"history": plan.name, "sample": actual})
                if plan.suite in (contract.trace_fields.SUITE, contract.trace_cursors.SUITE,
                                  contract.trace_errors.SUITE, contract.trace_prose.SUITE):
                    import trace_evidence
                    report["traceFacts"].append({"history": plan.name,
                                                 "sample": trace_evidence.project(step.expect, actual)})
                if plan.suite == contract.sfp_connectivity.SUITE:
                    report["proxyClients"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.retry_budget.SUITE:
                    report["retryBudgets"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.budget_sessions.SUITE:
                    report["sessionBudgets"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.budget_options.SUITE:
                    report["inheritedBudgets"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.read_deadlines.SUITE:
                    report["readDeadlines"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.catalog_deadlines.SUITE:
                    report["catalogDeadlines"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.timeout_tailable.SUITE:
                    report["tailDeadlines"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.timeout_streams.SUITE:
                    report["streamDeadlines"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.timeout_gridfs.SUITE:
                    report["gridfsDeadlines"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.timeout_transactions.SUITE:
                    report["transactionDeadlines"].append({"history": plan.name, "sample": actual})
                if plan.suite == contract.timeout_prose.SELECTION:
                    report["selectionDeadlines"].append({"history": plan.name, "sample": actual})
                if type(step) is ComparedCall:
                    report["sourceReviews"].append({"history": plan.name, "step": index, "rule": step.review.rule,
                                                    "matched": wire.comparison(step.review, actual)})
                try:
                    check(step.expect, actual, env, "helper")
                except Violation as error:
                    if plan.suite == contract.oidc_human.SUITE:
                        import oidc_human_target
                        oidc_human_target.construction_difference(plan, actual)
                    if type(step) is not ComparedCall:
                        raise
                    record_failure(target, failures, plan, index, step, error, terminal=True)
                    continue
                if plan.suite == contract.selection_prose.SUITE:
                    import selection_target
                    report["routerSelections"].append(selection_target.measurement(plan, actual))
                if plan.suite == contract.lag_prose.SUITE and step.command in ("ping", "insert"):
                    report["stalenessSamples"].append({"history": plan.name, "sample": actual})
                if plan.suite in (contract.heartbeat_prose.SUITE, contract.monitor_scenarios.SUITE):
                    import heartbeat_target
                    report["heartbeatSamples"].append(heartbeat_target.measurement(plan, actual))
                if plan.suite == contract.timeout_prose.BATCHES:
                    import timeout_target
                    report["timeoutSamples"].append(timeout_target.measurement(plan, actual))
                passed.update(step.rules)
                report["passedSteps"] += 1
            elif type(plan) is pool_events.Program and plan.profile in replica.PROXIED:
                import balanced_target
                index = 1
                observed = balanced_target.observe(deployment, plan)
                balanced_target.verify(plan, observed)
                passed.update(step.rules)
                report["passedSteps"] += 1
            elif type(plan) is pool_events.Program and plan.profile in (replica.AUTH_REPLICA, replica.AUTH_SINGLE):
                import auth_monitor_target
                import auth_target
                index = 1
                observer = auth_target if plan.profile == replica.AUTH_REPLICA else auth_monitor_target
                if plan.suite == contract.timeout_auth.SUITE:
                    import timeout_auth_target
                    observer = timeout_auth_target
                observed = observer.observe(deployment.port, deployment.trust, plan)
                if plan.suite == contract.timeout_auth.SUITE:
                    report["handshakeDeadlines"].append(observer.measurement(plan, observed))
                if plan.profile == replica.AUTH_SINGLE:
                    auth_monitor_target.verify(plan, observed)
                else:
                    check(step.expect, observed, env, "authenticated")
                passed.update(step.rules)
                report["passedSteps"] += 1
            elif type(plan) is pool_events.Program:
                import pool_target
                index = 1
                port = deployment.ports if multi else deployment.router_port if routed else deployment.port
                counts = pool_observations.observe(plan, pool_target.observe(port, plan), env)
                if counts is not None:
                    report["recoveryCounts"].append(counts)
                passed.update(step.rules)
                report["passedSteps"] += 1
            elif plan.name == monitored_interrupt.NAME:
                native = adapter.driver if isinstance(adapter, Adapters) else adapter
                with driver.live_interruption(native, deployment.port, plan) as advance:
                    for index, step in enumerate(plan.steps, 1):
                        check_public_result(plan, index, step, advance(), env, report, passed)
                        report["passedSteps"] += 1
            elif type(plan) is router_cache.Program:
                native = adapter.driver if isinstance(adapter, Adapters) else adapter
                with driver.live_router_cache(native, deployment.router_ports, plan, deployment.trust) as advance:
                    for index, step in enumerate(plan.steps, 1):
                        check_public_result(plan, index, step, advance(), env, report, passed)
                        report["passedSteps"] += 1
            elif type(plan) is ClientHistory and (plan.profile == search_service.PROFILE
                                                  or plan.name in driver.ADMIN_CONFIGS
                                                  or plan.name == driver.PRIMARY_CONTROL
                                                  or plan.name.startswith(driver.IDENTITY_PREFIX)
                                                  or plan.name.startswith(driver.SESSION_PREFIX)
                                                  or plan.name.startswith(driver.BOUND_CURSORS)
                                                  or plan.name.startswith(driver.WATCH_POSITIONS)
                                                  or plan.name.startswith("driver-constraint_pipeline_changeStream")):
                native = adapter.driver if isinstance(adapter, Adapters) else adapter
                search = plan.profile == search_service.PROFILE
                if search:
                    open_calls = driver.live_search_constraint
                elif plan.name in driver.ADMIN_CONFIGS:
                    open_calls = driver.live_admin_config
                elif plan.name == driver.PRIMARY_CONTROL:
                    open_calls = driver.live_primary_control
                elif plan.name.startswith(driver.IDENTITY_PREFIX):
                    open_calls = driver.live_identity
                elif plan.name.startswith(driver.SESSION_PREFIX):
                    open_calls = driver.live_session_selector
                elif plan.name.startswith(driver.BOUND_CURSORS):
                    open_calls = driver.live_cursor_command
                else:
                    open_calls = driver.live_watch_constraint
                port = deployment.ports if multi else deployment.router_port if routed else deployment.port
                with open_calls(native, port, plan, env) as advance:
                    for index, step in enumerate(plan.steps, 1):
                        with deployment.search.constraint(step, env) if search else nullcontext():
                            actual = advance()
                        try:
                            check_public_result(plan, index, step, actual, env, report, passed)
                        except Violation as error:
                            failed_call(target, plan, index, step, actual, report, error)
                            continue
                        report["passedSteps"] += 1
            elif (type(plan) is ClientHistory and plan.name == maintenance.RETRY or
                  type(plan) is server_faults.Native and plan.suite == maintenance.CONTROL_SUITE):
                native = adapter.driver if isinstance(adapter, Adapters) else adapter
                attempts = {}
                with driver.live_compaction(native, deployment.port, plan, attempts) as advance:
                    for index, step in enumerate(plan.steps, 1):
                        actual = advance()
                        check_public_result(plan, index, step, actual, env, report, passed)
                        if type(step) is maintenance.Transition:
                            report["compactionAttempts"].append({"history": plan.name, "step": index,
                                                                "calls": attempts.pop("calls")})
                        report["passedSteps"] += 1
            elif type(plan) is isolation_client.Program:
                native = adapter.driver if isinstance(adapter, Adapters) else adapter
                with driver.live_isolation(native, deployment.ports, plan) as advance:
                    for index, step in enumerate(plan.steps, 1):
                        if type(step) is isolation_client.Controlled:
                            deployment.transition(step)
                        check_public_result(plan, index, step, advance(), env, report, passed)
                        report["passedSteps"] += 1
            elif type(plan) is key_vault.Program and step.request.get("kmipStream") is True:
                import kmip_target
                native = adapter.driver if isinstance(adapter, Adapters) else adapter
                index = 1
                actual = kmip_target.observe(native, deployment.port, plan)
                report["kmipStreams"].append({"history": plan.name, "sample": actual})
                check_vault_observation(target, plan, index, step, actual, env, report, passed)
            elif type(plan) is key_vault.Program and step.request.get("automaticBatch") is True:
                import automatic_target
                native = adapter.driver if isinstance(adapter, Adapters) else adapter
                index = 1
                actual = automatic_target.observe(native, deployment.port, plan)
                report["automaticBatches"].append({"history": plan.name, "sample": actual})
                check_vault_observation(target, plan, index, step, actual, env, report, passed)
            elif type(plan) in (queryable.Program, key_vault.Program):
                native = adapter.driver if isinstance(adapter, Adapters) else adapter
                with driver.live_encryption(native, deployment.port, plan, env) as advance:
                    for index, step in enumerate(plan.steps, 1):
                        check_vault_observation(target, plan, index, step, advance(), env, report, passed)
            elif type(plan) is cursor_outage_client.Program:
                native = adapter.driver if isinstance(adapter, Adapters) else adapter
                for port, segment in cursor_clients(plan, deployment):
                    step = segment.steps[0]
                    start = index + 1
                    index = start
                    try:
                        if cursor_outage_client.between_calls(segment):
                            with driver.live_cursor(native, port, segment) as advance:
                                for index, step in enumerate(segment.steps, start):
                                    if cursor_outage_client.RESUME in step.rules:
                                        deployment.transition_data(restore=False)
                                    actual = advance()
                                    check_public_result(plan, index, step, actual, env, report, passed)
                                    report["passedSteps"] += 1
                            continue
                        observed = driver.invoke(native, port, segment)
                    except driver.MalformedReply as error:
                        raise driver.MalformedReply(start - 1 + error.index, error) from error
                    for index, (step, actual) in enumerate(zip(segment.steps, observed, strict=True), start):
                        check_public_result(plan, index, step, actual, env, report, passed)
                        report["passedSteps"] += 1
            elif "api" in step.request:
                if logging:
                    # No process intervention between C calls. For reopen,
                    # move the file before the entire private program starts.
                    action = rotation_bson.action(plan.steps[2]) if plan.name.startswith(rotation_bson.PREFIX) else step
                    before = log_target.prepare(deployment, action)
                port = deployment.ports if multi else deployment.router_port if routed else deployment.port
                if session_preference.routed(plan):
                    port = deployment.session_port(plan)
                if plan.profile in server_routers.PAIRS:
                    port = deployment.router_ports
                if plan.profile == replica.BALANCED:
                    from mongo80 import balanced_cursor_faults as faults
                    port = deployment.balanced["single" if faults.registered(plan) else "multiple"]
                if type(plan) is descriptions.View:
                    env[descriptions.ADDRESS.name] = f"127.0.0.1:{port}"
                native = adapter.driver if isinstance(adapter, Adapters) else adapter
                batch = (registration_inputs(plan, deployment)
                         if plan.name == "driver-" + registration_option_pairs.REGISTER else plan)
                if plan.profile in contract.compression_ping.ENABLED:
                    import compression_target
                    observations = compression_target.observe(native, deployment, plan)
                else:
                    observations = (driver.invoke(native, port, plan, trust=deployment.trust) if secure
                                    else driver.observe(native, port, batch))
                if type(plan) is server_faults.Native:
                    # The adapter completes the batch before any application assertion can fail.
                    # Reuse this private server only after an acknowledged disable.
                    safe_to_reuse = controls_disabled(plan, observations)
                for index, (step, actual) in enumerate(zip(plan.steps, observations, strict=True), 1):
                    if logging and plan.name.startswith(rotation_bson.PREFIX):
                        if step.command == "logRotate":
                            rotation_bson.verify(step, before, log_target.capture(deployment))
                    elif logging:
                        rotation.verify(step, before, log_target.capture(deployment))
                    try:
                        check_public_result(plan, index, step, actual, env, report, passed)
                    except Violation as error:
                        failed_call(target, plan, index, step, actual, report, error)
                        if plan.name == "driver-maintenance_auto":
                            # Retain the first-attempt failure. Classify only a complete
                            # ObjectIsBusy reply with the exact command-started event.
                            try:
                                check(maintenance.busy_reply(step), actual, {})
                            except Violation:
                                failures[-1]["compactionBusy"] = False
                            else:
                                failures[-1]["compactionBusy"] = True
                        continue
                    report["passedSteps"] += 1
            else:
                with ExitStack() as sockets:
                    connections = {}
                    responses = wire.ResponseStream()
                    pending = []
                    interruption = None
                    stepdown_sent = None
                    early = {i - s.start_before: (i, s) for i, s in enumerate(plan.steps, 1) if s.start_before}
                    inflight = {}
                    probes = None
                    for index, step in enumerate(plan.steps, 1):
                        presence = []
                        if type(step) is fail_points.Probe:
                            if probes is None:
                                import failpoint_target
                                probes = failpoint_target.Connections(sockets, deployment.port, plan)
                            probes.check(index, step)
                            passed.update(step.rules)
                            report["passedSteps"] += 1
                            continue
                        if logging:
                            before = log_target.prepare(deployment, step)
                            if "log.activity" in step.rules:
                                sockets.close()
                                connections.clear()
                        if type(step) is shard_admission.ChangeRole:
                            if inflight or pending or plan.profile != replica.CANDIDATE:
                                raise ValueError("invalid prospective shard restart")
                            sockets.close()
                            connections.clear()
                            deployment.change_candidate(step.to_shard)
                        if type(step) in (outage.StopData, outage.RestoreData):
                            if inflight or pending or plan.profile != replica.SHARDS:
                                raise ValueError("invalid private member transition")
                            sockets.close()
                            connections.clear()
                            deployment.transition_data(restore=type(step) is outage.RestoreData)
                        if step.reopen_before:
                            if pending and type(pending[-1].expect) is InterruptCommit:
                                # Retain the client socket up to the interruption.
                                # Reading a complete response would serialize
                                # the commit and remove the race being tested.
                                if interruption.member == "both":
                                    deployment.reopen(interrupting_commit=True)
                                else:
                                    deployment.reopen_member(interruption.member)
                                sockets.close()
                            else:
                                sockets.close()
                                if type(step) is oplog.CleanRestart:
                                    deployment.reopen_oplog(plan, step)
                                else:
                                    deployment.reopen()
                            env = {key: env[key] for key in step.preserve}
                            if plan.profile in replica.REOPEN:
                                env.update(member_bindings(deployment))
                            connections.clear()
                        if multi:
                            if step.member_event:
                                if inflight or pending:
                                    raise ValueError("cannot interrupt a voter with pending messages")
                                sockets.close()
                                connections.clear()
                                deployment.transition(step)
                            if plan.name == await_commit.NAME and step.start_before:
                                voter_target.require_pending(inflight, awaiting=True)
                            port = deployment.select(step, env)
                        elif isinstance(step, owners.DataStep):
                            port = deployment.data_port
                        elif isinstance(step, routed_txn.SecondRouter):
                            port = deployment.router_ports[1]
                        elif isinstance(step, balanced.Socket):
                            port = deployment.balanced[step.via]
                        else:
                            port = deployment.router_port if routed and not step.on_member else deployment.port
                        channel = connection_key(port, step)
                        if type(step) is balanced_disconnect.Disconnect:
                            if pending or inflight or responses.previous is not None:
                                raise ValueError("pending commands during load balanced disconnect")
                            disconnect_application(plan, step, connections, deployment.balanced["single"])
                        if type(step) is wire_compression.Reconnect:
                            if (pending or inflight or responses.previous is not None or channel not in connections
                                    or not contract.registered_compression(plan, "wire")):
                                raise ValueError("invalid compression reconnect")
                            connections.pop(channel).close()
                        if channel not in connections:
                            if plan.profile == replica.X509:
                                present = plan.name != certificate_users.WITHOUT_LEAF
                                stream = transport.connect(port, deployment.trust, client=present)
                            else:
                                stream = transport.connect(port, deployment.trust) if secure else wire.connect(port)
                            connections[channel] = sockets.enter_context(stream)
                        connection = connections[channel]
                        if multi and step.fresh_client:
                            connection = sockets.enter_context(wire.connect(port))
                        # The index build must still be pending. A failed
                        # donor can reply before its last recipient cleans up.
                        if multi and inflight and not step.start_before and plan.name != reshard_recovery.NAME:
                            voter_target.require_pending(inflight, awaiting=plan.name == await_commit.NAME)
                        if index in early:
                            number, write = early[index]
                            peer = sockets.enter_context(wire.connect(port))
                            wire.dispatch(peer, number, write, env)
                            inflight[number] = peer
                        if type(step.expect) is InterruptCommit:
                            delay = step.expect.delay_ms
                            if (pending or inflight or interruption is not None or target == "memory"
                                    or type(delay) is not int or delay not in transfer_restart.DELAYS_MS
                                    or plan not in contract.interrupted_commits()):
                                raise ValueError("unreviewed interrupted commit")
                            wire.dispatch(connection, index, step, env)
                            if delay:
                                time.sleep(delay / 1000)
                            interruption = step.expect
                            pending.append(step)
                            continue
                        if step.start_before:
                            check(step.expect, wire.completion(inflight.pop(index), index, step), env)
                            matched = None
                        elif isinstance(step, exhaust.Turn):
                            responses.exchange(connection, index, step, env)
                            matched = None
                        elif plan.profile == replica.CERTS:
                            matched = certificate_target.perform(deployment, connection, index, step, env)
                        elif type(step.expect) is ProcessExit:
                            matched = shutdown_target.execute(deployment, connection, index, step, env)
                        elif type(step) is shard_analysis.Analyze:
                            check(step.expect, shell_client.invoke(adapter.shell, port, step), env, "mongosh")
                            matched = None
                        elif type(step) is external_pipes.Input:
                            with pipe_target.feeds(deployment, step):
                                matched = wire.exchange(connection, index, step, env)
                        elif type(step) is owners.PausedDrain and "owners.wait_balancer" in step.rules:
                            reply = wire.observe(connection, index, step, env)
                            try:
                                check(step.expect, reply, env)
                            except Violation as error:
                                # An unexpected terminal state still fails the poll.
                                # Only this exact response has diagnostic postconditions.
                                try:
                                    check(step.removed, reply, {})
                                except Violation:
                                    raise error from None
                                if not independent_tail(plan, index):
                                    raise
                                record_failure(target, failures, plan, index, step, error, continued=True)
                                removed_early = True
                                continue
                            matched = None
                        elif (step.command in ("commitReshardCollection", "abortReshardCollection")
                              and issued_resharding(plan, index)):
                            if pending or set(inflight) != {index + 1}:
                                raise ValueError("missing outstanding replacement")
                            reply = wire.observe(connection, index, step, env)
                            try:
                                check(step.expect, reply, env)
                            except Violation as error:
                                # A missing coordinator still fails the decision. Read
                                # the original socket before any state assertions.
                                try:
                                    check(fail(339), reply, {})
                                except Violation:
                                    raise error from None
                                record_failure(target, failures, plan, index, step, error, continued=True)
                                key = "commitCode" if step.command == "commitReshardCollection" else "abortCode"
                                failures[-1][key] = 339
                                continue
                            matched = None
                        elif type(step) is owners.PausedDrain and removed_early:
                            matched = wire.exchange(connection, index, step.after_removal(), env)
                        elif type(step) is search_service.Exchange:
                            with deployment.search.exchange(step, env):
                                matched = wire.exchange(connection, index, step, env)
                        elif plan.profile == search_service.PROFILE:
                            with deployment.search.constraint(step, env):
                                matched = wire.exchange(connection, index, step, env)
                        elif not backup_barriers.DEADLINES.isdisjoint(step.rules):
                            matched = backup_deadline(plan, index, connection, port, env)
                        elif index_cleanup.DROP in step.rules:
                            matched = check_cleanup(connection, deployment, plan, index, env)
                        elif {"sampler.read", "sampler.write"}.intersection(step.rules):
                            matched = wire.exchange(connection, index, step, env, workload=plan.steps[index - 2])
                        elif {"transfer.active", "transfer.online", "transfer.abort"}.intersection(step.rules):
                            move_socket, = inflight.values()
                            matched = wire.exchange(connection, index, step, env, moving=move_socket)
                        else:
                            try:
                                paths = reply_observations.selected(step)
                                if "force.down" in step.rules:
                                    stepdown_sent = time.monotonic()
                                elif "force.release" in step.rules:
                                    verify_unfreeze(stepdown_sent)
                                transaction = transaction_observations.selected(step)
                                if paths or transaction or type(step) is query_logs.Observe:
                                    def checked(value):
                                        if type(step) is query_logs.Observe:
                                            log_target.query_events(deployment, step, value)
                                        if paths:
                                            presence.extend(reply_observations.sample(paths, value))
                                        if transaction:
                                            observation = transaction_observations.sample(plan.name, index, step, value)
                                            report["transactionOutcomes"].append(observation)

                                    matched = wire.exchange(connection, index, step, env, checked=checked)
                                else:
                                    matched = wire.exchange(connection, index, step, env)
                            except (wire.ReplyMismatch, wire.SyncSourceTimeout) as error:
                                timeout = isinstance(error, wire.SyncSourceTimeout)
                                chaining = isinstance(error, wire.ChainingMismatch)
                                terminal = type(error) is wire.ReplyMismatch and terminal_review(plan, index)
                                if logging and terminal and same_pattern(plan, contract.rotation_option_pairs.logging()):
                                    after = log_target.after(deployment, step, connection)
                                    try:
                                        rotation.verify(step, before, after)
                                    except Violation as file_error:
                                        # The command has already failed. Preserve both reasons and
                                        # the independent predicate on the decoded reply.
                                        error = wire.ReplyMismatch(f"{error}. {file_error}", error.comparison)
                                elif (logging or pending or inflight or not terminal and not independent_tail(
                                        plan, index, sync_timeout=timeout, chaining=chaining)):
                                    raise
                                if step.review:
                                    if type(error) is not wire.ReplyMismatch or type(error.comparison) is not bool:
                                        raise
                                    report["sourceReviews"].append({"history": plan.name, "step": index,
                                                                    "rule": step.review.rule,
                                                                    "matched": error.comparison})
                                record_failure(target, failures, plan, index, step, error,
                                               continued=not terminal, terminal=terminal)
                                continue
                        if multi:
                            deployment.verify_window(step)
                            if plan.name in partition_source.NAMES and step.member_event == "restore":
                                report["partitions"].append(deployment.observation())
                            if plan.name == await_commit.NAME and step.start_before:
                                report["awaitData"].append(deployment.completion())
                        if "force.release" in step.rules:
                            verify_unfreeze(stepdown_sent)
                            stepdown_sent = None
                        if logging:
                            try:
                                rotation.verify(step, before, log_target.after(deployment, step, connection))
                            except rotation.MissingRecord as error:
                                if not independent_tail(plan, index):
                                    raise
                                record_failure(target, failures, plan, index, step, error, continued=True)
                                continue
                        if step.expect is None:
                            pending.append(step)
                            continue
                        if presence:
                            site = reply_observations.site(plan.name, index, step)
                            report["optionalReplies"].extend({**site, **row} for row in presence)
                        if step.review:
                            report["sourceReviews"].append({"history": plan.name, "step": index,
                                                            "rule": step.review.rule, "matched": matched})
                        for confirmed in [*pending, step]:
                            passed.update(confirmed.rules)
                            report["passedSteps"] += 1
                        pending.clear()
                    if responses.sent:
                        report["responseStreams"].append({"history": plan.name, "requests": responses.sent,
                                                          "pushedReplies": responses.pushed})
                    if interruption is not None:
                        choice = env.get(("agreement", transfer_restart.CHOICE))
                        if choice not in (("choice", 0), ("choice", 1)):
                            raise Violation("missing recovery snapshot agreement")
                        outcome = {"history": plan.name, "delayMS": interruption.delay_ms,
                                   "outcome": ("unchanged", "transferred")[choice[1]]}
                        if interruption.member != "both":
                            outcome["restartedMember"] = interruption.member
                        report["interruptedCommits"].append(outcome)
            if len(failures) == failure_count:
                report["passedHistories"] += 1
        except (Violation, OSError, ValueError, targets.StartupError) as error:
            if isinstance(error, driver.MalformedReply):
                index = error.index
                step = plan.steps[index - 1]
            record_failure(target, failures, plan, index, step, error)
            if (not safe_to_reuse or plan.name in (server_faults.INIT, server_routers.INIT)
                    or plan.name in replica.SETUPS.values() or plan.name in certificate_users.REGISTRATIONS.values()
                    or isinstance(error, targets.StartupError)):
                report.setdefault("blocked", []).extend(h.name for h in plans[position + 1:])
                break
        finally:
            if "historyTimes" in report:
                report["historyTimes"].append({"history": plan.name, "profile": plan.profile,
                                               "seconds": round(time.perf_counter() - started, 3)})
    report["passingWitnesses"] = dict(passed)


def private_catalogs(plan):
    """Direct requests and rename endpoints in the model's reserved database prefix."""
    for step in plan.steps:
        request = step.request
        if "api" in request:
            candidates = [request.get("database"), request.get("newDatabase")]
            command = request.get("command", {})
        else:
            candidates = [request.get("$db")]
            command = request
        if step.command == "renameCollection" and isinstance(command, dict):
            for field in ("renameCollection", "to"):
                value = command.get(field)
                if isinstance(value, str):
                    candidates.append(value.partition(".")[0])
        for name in candidates:
            if isinstance(name, str) and name.startswith(("catalog_", "enumerate_")):
                yield name


def deployments(plans):
    for profile, group in deployment_groups(plans):
        owners = {}
        for plan in group:
            for name in set(private_catalogs(plan)):
                if name in owners:
                    raise ValueError(f"shared private database {name} in {owners[name]} and {plan.name}")
                owners[name] = plan.name
        yield profile, group


MEMBER_OBSERVERS = (*contract.catalog_enumeration.SUITES, contract.secondary_seeds.SUITE)


def enumeration_groups(profile, plans, setup=()):
    """Only registered catalog and secondary-seed probes can share this deployment."""
    observers = (*contract.catalog_enumeration.registered(), *contract.secondary_seeds.histories())
    allowed = {p.name: p for p in observers if p.profile == profile}
    shared = []
    for plan in plans:
        if type(plan) is driver_helpers.Program and plan.suite in MEMBER_OBSERVERS:
            if plan.name not in allowed or not same_pattern(plan, allowed[plan.name]):
                raise ValueError("unregistered catalog enumeration or secondary seed")
            if plan.suite == contract.secondary_seeds.SUITE and plan in shared:
                raise ValueError("duplicate secondary seed observation")
            shared.append(plan)
        else:
            yield profile, [*setup, plan]
    if shared:
        yield profile, [*setup, *shared]


def deployment_groups(plans):
    """Isolate process and replica settings, even if a history fails mid-change."""
    for profile in dict.fromkeys(p.profile for p in plans):
        group = [p for p in plans if p.profile == profile]
        if profile in contract.ocsp_prose.PROFILES:
            for program in group:
                import ocsp_target
                if not ocsp_target.registered(program):
                    raise ValueError("invalid OCSP test program")
                yield profile, [program]
            continue
        if profile in (server_faults.PROFILE, server_routers.PROFILE):
            model = server_faults if profile == server_faults.PROFILE else server_routers
            if any(type(p) in (pool_events.Program, driver_helpers.Program) for p in group):
                allowed = pool_faults.histories() + driver_helpers.histories()
                if any(p.name == contract.server_choice.NAME for p in group):
                    allowed.append(contract.server_choice.window_program(contract.sources.rows("selection_fixtures")))
                if group[0] != model.bootstrap() or any(p not in allowed for p in group[1:]):
                    raise ValueError("invalid private driver fault schedule")
                # Give each SRV monitor its own client on the same newly
                # initialized routers. The test addresses change together.
                polls = [p for p in group[1:] if p.suite == contract.srv_rescans.SUITE]
                if polls:
                    if profile != server_routers.PROFILE or len({p.name for p in polls}) != len(polls):
                        raise ValueError("invalid SRV monitor group")
                    yield profile, [group[0], *polls]
                separate = [p for p in group[1:] if p.suite != contract.srv_rescans.SUITE]
                yield from enumeration_groups(profile, separate, group[:1])
                continue
            if group[0] != model.bootstrap() or any(type(p) is not server_faults.Native for p in group[1:]):
                raise ValueError("private server fault bootstrap missing or invalid program")
            yield profile, group
            continue
        if profile == fail_points.PROFILE:
            # CMAP unit scripts create fresh driver pools. Their only server
            # traffic is establishing connections. Fault scripts stay isolated.
            unit = []
            if any(getattr(p, "suite", None) == contract.cmap_scripts.SUITE for p in group):
                registered = {p.name: p for p in contract.cmap_scripts.histories(contract.sources.rows("cmap_scripts"))}
                rest = []
                for p in group:
                    if getattr(p, "suite", None) != contract.cmap_scripts.SUITE:
                        rest.append(p)
                        continue
                    if not same_pattern(p, registered.pop(p.name, None)):
                        raise ValueError("invalid or repeated CMAP program")
                    (rest if p.steps[0].request["integration"] else unit).append(p)
                group = rest
            if unit:
                yield profile, unit
            if any(getattr(p, "suite", None) == contract.srv_validators.SUITE for p in group):
                # The resolver is restored after each client. These programs
                # only issue ping and need no server setup or fail point.
                registered = {p.name: p for p in contract.srv_validators.histories()}
                initial, rest = [], []
                for p in group:
                    if getattr(p, "suite", None) != contract.srv_validators.SUITE:
                        rest.append(p)
                    elif same_pattern(p, registered.pop(p.name, None)):
                        initial.append(p)
                    else:
                        raise ValueError("invalid or repeated initial SRV program")
                yield profile, initial
                group = rest
            yield from enumeration_groups(profile, group)
            continue
        if profile == replica.X509:
            # Distinct role assignments never coexist. Each group has
            # a fresh administrator, certificate and one external user.
            for scope, name in certificate_users.REGISTRATIONS.items():
                cases = [p for p in group if certificate_users.setup_name(p.name) == name]
                if not cases:
                    continue
                setup = [p for p in cases if p.name == name]
                if not same_pattern(setup, [certificate_users.registration(scope)]):
                    raise ValueError("certificate account registration required")
                yield profile, [*setup, *(p for p in cases if p.name != name)]
            continue
        if profile == replica.VOTERS:
            routed = [p for p in group if p.name == session_preference.INIT or session_preference.routed(p)]
            if routed:
                voter_target.require_session_group(routed)
                yield profile, routed
                group = [p for p in group if p.name != session_preference.INIT and not session_preference.routed(p)]
                if not group:
                    continue
            if voter_target.partition_selection(group):
                for plan in group:
                    yield profile, [plan]
                continue
            if (voter_target.await_selection(group)
                    or voter_target.discovery_selection(group)
                    or voter_target.sync_selection(group)
                    or voter_target.recovery_selection(group) or voter_target.timeout_selection(group)
                    or voter_target.routed_lag_selection(group)):
                yield profile, group
                continue
            if group[0].name != replica.VOTER_INIT:
                raise ValueError("missing or out-of-order voting group setup")
            first, *cases = group
            if any(type(p) is driver_helpers.Program for p in cases):
                if not same_pattern(first, voters.bootstrap()) or any(
                        type(p) is not driver_helpers.Program or p.suite not in MEMBER_OBSERVERS
                        for p in cases):
                    raise ValueError("unregistered voting group enumeration")
                yield from enumeration_groups(profile, cases, [first])
                continue
            isolated = {"replSetStepDown", "replSetMaintenance", "replSetSyncFrom", "setDefaultRWConcern"}
            shared = [p for p in cases if not any(s.command in isolated or getattr(s, "member_event", "")
                                                   for s in p.steps)]
            if shared or not cases:
                yield profile, [first, *shared]
            for plan in cases:
                if plan not in shared:
                    yield profile, [first, plan]
            continue
        if profile in ("secure", replica.CERTS, lifecycle.PROFILE) or profile in rotation.MODES:
            for plan in group:
                yield profile, [plan]
            continue
        if profile == replica.AUTH_MATRIX:
            allowed = {p.name: p for p in contract.sfp_connectivity.histories()}
            if any(p.name not in allowed or not same_pattern(p, allowed[p.name]) for p in group):
                raise ValueError("invalid private TLS application matrix")
            for p in group:
                yield profile, [p]
            continue
        if profile == replica.AUTH_SINGLE:
            allowed = {p.name: p for p in (*contract.monitoring_programs(), *contract.scram_prose.histories(),
                                           *contract.foreground_checks.histories(),
                                           *contract.session_identities.histories(),
                                           *contract.scram_reconnect.histories(),
                                           *contract.background_auth.histories())}
            if any(p.name not in allowed or not same_pattern(p, allowed[p.name]) for p in group):
                raise ValueError("invalid authenticated monitoring schedule or authentication fixture")
            for p in group:
                yield profile, [p]
            continue
        if profile == replica.AUTH_REPLICA:
            setup, *cases = group
            allowed = {p.name: p for p in auth_retries.histories()}
            if (not same_pattern(setup, auth_retries.bootstrap())
                    or any(p.name not in allowed or not same_pattern(p, allowed[p.name]) for p in cases)):
                raise ValueError("invalid authenticated retry schedule")
            if not cases:
                yield profile, [setup]
            for case in cases:
                yield profile, [setup, case]
            continue
        if profile == oidc.PROFILE:
            allowed = {p.name: p for p in oidc.histories()}
            if any(not same_pattern(p, allowed.get(p.name)) for p in group):
                raise ValueError("unregistered OIDC protocol program")
            for plan in group:
                yield profile, [plan]
            continue
        if profile in (*replica.VAULT_PROFILES, replica.QUERYABLE):
            setup, *cases = group
            qe = profile == replica.QUERYABLE
            required = queryable.bootstrap() if qe else key_vault.bootstrap(profile)
            programs = contract.queryable_programs() if qe else contract.vault_programs()
            allowed = {p.name: p for p in programs if p.profile == profile}
            if not same_pattern(setup, required) or any(
                    not same_pattern(p, allowed.get(p.name)) for p in cases):
                raise ValueError("unregistered key vault program")
            if not cases:
                yield profile, [setup]
            for case in cases:
                yield profile, [setup, case]
            continue
        if profile in (replica.SECURE, replica.SECURE_ROUTER):
            first, *cases = group
            if profile == replica.SECURE_ROUTER:
                allowed = (command_directory.anonymous(profile), command_directory.anonymous_client(profile),
                           router_cache.history())
                if (not same_pattern(first, command_directory.bootstrap())
                        or any(not any(same_pattern(case, p) for p in allowed) for case in cases)):
                    raise ValueError("invalid secure router bootstrap or program")
            elif not same_pattern(first, replica.secure_bootstrap()):
                raise ValueError("secure replica bootstrap missing or out of order")
            if not cases:
                yield profile, [first]
            for plan in cases:
                yield profile, [first, plan]
            continue
        if profile == replica.SHARDS:
            if group[0] != owners.bootstrap():
                raise ValueError("missing or out-of-order two-shard bootstrap")
            repeated = [p for p in group[1:] if any(getattr(s, "reopen_before", False) or "jumbo.imbalance" in s.rules
                        or s.command in ("setParameter", "setDefaultRWConcern", "setFeatureCompatibilityVersion", "removeShard",
                                         "movePrimary", "moveCollection", "moveChunk", "moveRange", "addShard",
                                         "transitionToDedicatedConfigServer", "clearJumboFlag")
                        for s in p.steps)]
            ordinary = [p for p in group if p not in repeated]
            if not repeated or len(ordinary) > 1:
                yield profile, ordinary
            for plan in repeated:
                yield profile, [group[0], plan]
            continue
        if profile in replica.PROXIED:
            setup, *cases = group
            secure = profile == replica.AUTH_BALANCED
            required = lb_programs.bootstrap() if secure else balanced.bootstrap()
            if not same_pattern(setup, required):
                raise ValueError("missing private load balancer setup")
            allowed = {p.name: p for p in lb_programs.histories() if p.profile == profile}
            if secure:
                allowed.update({p.name: p for p in contract.service_certificates.histories()})
            if not secure:
                allowed.update({p.name: p for p in (*balanced.wire_cases()[1:], balanced.client())})
                allowed.update({p.name: p for p in balanced_logs.histories()})
                allowed.update({p.name: p for p in contract.generic_commands.histories() if p.profile == profile})
            if any(p.name not in allowed or not same_pattern(p, allowed[p.name]) for p in cases):
                raise ValueError("unregistered load balanced program")
            if not cases:
                yield profile, [setup]
            for p in cases:
                yield profile, [setup, p]
            continue
        if profile in (replica.ROUTER, replica.PRESET):
            setup, *others = group
            if setup.name != replica.SETUPS[profile]:
                raise ValueError("missing or out-of-order router setup")
            shared, private = [], []
            for plan in others:
                # Cluster-wide settings and global consistency checks need
                # a fresh deployment even if an earlier history failed.
                isolated = plan.name in contract.applied_cases() or any(
                               s.command in ("prepareTransaction", "balancerStart", "balancerStop", "addShardToZone",
                                             "removeShardFromZone", "updateZoneKeyRange", "reshardCollection",
                                             "unshardCollection", "moveCollection", "movePrimary",
                                             "addShard", "removeShard", "transitionToDedicatedConfigServer",
                                             "cleanupOrphaned", "flushRouterConfig", "autoCompact", "setParameter",
                                             "validateDBMetadata", "setDefaultRWConcern") or
                               s.command == "checkMetadataConsistency" and s.request.get("$db") == "admin"
                               for s in plan.steps)
                (private if isolated else shared).append(plan)
            if shared or not private:
                yield profile, [setup, *shared]
            for plan in private:
                yield profile, [setup, plan]
            continue
        if profile == replica.CANDIDATE:
            setup, *cases = group
            if setup != shard_admission.bootstrap() or any(p not in shard_admission.histories()[1:] for p in cases):
                raise ValueError("shard candidate bootstrap missing or unregistered program")
            if not cases:
                yield profile, [setup]
            for plan in cases:
                yield profile, [setup, plan]
            continue
        if profile == replica.SHARD_ROUTERS:
            if not same_pattern(group[0], transfer_handoff.bootstrap()):
                raise ValueError("two-shard handoff bootstrap missing")
            clients, watches = [group[0]], []
            for plan in group[1:]:
                if same_pattern(plan, contract.router_watches().get(plan.name)):
                    watches.append(plan)
                elif plan in contract.handoff_cases():
                    clients.append(plan)
                else:
                    raise ValueError("two-shard handoff unregistered program")
            if not watches or len(clients) > 1:
                yield profile, clients
            for plan in watches:
                yield profile, [group[0], plan]
            continue
        if profile == replica.ROUTERS:
            if group[0] != routed_txn.bootstrap():
                raise ValueError("two-router bootstrap missing or out of order")
            # Both commit counters and the settings cache are shared.
            # Keep each recovery and each global change on a fresh pair.
            isolated = {p.name for p in routed_txn.recoveries()}
            shared = [group[0]]
            for plan in group[1:]:
                if plan.name in isolated or any(s.command == "setDefaultRWConcern" for s in plan.steps):
                    yield profile, [group[0], plan]
                else:
                    shared.append(plan)
            if len(shared) > 1 or len(group) == 1:
                yield profile, shared
            continue
        if profile == replica.SAMPLING:
            if group[0].name != replica.SAMPLING_INIT:
                raise ValueError("query sampling bootstrap missing or out of order")
            yield profile, group
            continue
        if profile in replica.REOPEN:
            if group[0].name != replica.SETUPS[profile]:
                raise ValueError("replica bootstrap missing or out of order")
            primary, *rest = group
            if profile == replica.STORE and rest:
                # Give each local assertion its own observed refresh window.
                for plan in rest:
                    yield profile, [primary, plan]
                continue
            shared, private = [], []
            for plan in rest:
                isolated = (plan.name in contract.applied_cases()
                            or plan.name == required_api.PREFIX + "replica"
                            or plan.name.startswith("driver-txn_bulk_pages_")
                            or type(plan) in (pool_events.Program, driver_helpers.Program)
                            or any(step.command in replica.PRIVATE_COMMANDS for step in plan.steps))
                (private if isolated else shared).append(plan)
            if shared or not private:
                yield profile, [primary, *shared]
            for plan in private:
                yield profile, [primary, plan]
            continue
        shared = []
        private = {"setParameter", "setClusterParameter", "validateDBMetadata", "createUser", "usersInfo", "updateUser",
                   "fsyncUnlock", "currentOp", "profile", "autoCompact", "setFeatureCompatibilityVersion",
                   "dropConnections"}
        for plan in group:
            if type(plan) in (pool_events.Program, driver_helpers.Program) or any(s.command in private for s in plan.steps):
                if shared:
                    yield profile, shared
                    shared = []
                yield profile, [plan]
            else:
                shared.append(plan)
        if shared:
            yield profile, shared


def settle_stepdown(deployment, plan):
    """Do not signal a private member during the election triggered by unfreeze."""
    from mongo80 import operation_option_pairs as operations, secondary_reconfiguration
    if deployment.profile != "replica":
        return
    driver = type(plan) is ClientHistory
    name = plan.name.removeprefix("driver-")
    if name.startswith("topology_force_"):
        plans = secondary_reconfiguration.histories(driver=driver)
    elif name.startswith(operations.PREFIX + "stepdown_"):
        plans = operations.histories(driver=driver)
        if driver:
            plans = stable_client.ordinary(plans)
    else:
        return
    if not any(same_pattern(p, plan) for p in plans):
        raise ValueError("unregistered single-member stepdown")
    # This readiness barrier earns no step or option credit. It runs
    # only after all observations, including the zero freeze response.
    with wire.connect(deployment.port) as stream:
        wire.exchange(stream, 1, replica.bootstrap().steps[1], member_bindings(deployment))


def run_group(target, binary, profile, group, report, adapter):
    with tempfile.TemporaryDirectory(prefix="mongo-contract-") as tmp, ExitStack() as processes:
        try:
            if profile == replica.VOTERS:
                deployment = processes.enter_context(voter_target.deployment(target, binary, Path(tmp), group))
            elif profile in contract.ocsp_prose.PROFILES:
                import ocsp_target
                deployment = processes.enter_context(ocsp_target.deployment(target, binary, Path(tmp), group))
            else:
                options = {}
                if (target == "mongodb" and profile == "replica" and len(group) == 2
                        and group[-1].name.startswith("driver-txn_bulk_pages_")):
                    from mongo80 import bulk_pages
                    if not bulk_pages.registered(group[-1]):
                        raise ValueError("unregistered bulk transaction")
                    options["large_transaction"] = True
                if any(required_api.selected(p) for p in group):
                    if target != "mongodb" or not required_api.isolated(group):
                        raise ValueError("unregistered required API deployment")
                    options["api_fixture"] = group[-1].name != required_api.PREFIX + "ordinary"
                deployment = processes.enter_context(targets.Deployment(target, binary, Path(tmp), profile, **options))
        except targets.StartupError as error:
            # Keep local diagnostics on the console, never in a verdict.
            print(f"{target} {profile} startup failed: {error.__cause__}", flush=True)
            report["failures"].append({"type": "startup", "profile": profile,
                                       "reason": str(error), "history": group[0].name,
                                       "step": 0, "obligations": [], "command": None})
            report["blocked"].extend(h.name for h in group)
            return
        execute(target, group, deployment, report, adapter)
        try:
            settle_stepdown(deployment, group[-1])
        except (Violation, RuntimeError, OSError):
            report["failures"].append({"type": "shutdown", "profile": profile,
                                       "reason": "private member did not become ready after unfreeze",
                                       "history": group[-1].name, "step": 0, "obligations": [], "command": None})
        try:
            processes.close()
        except (RuntimeError, OSError) as error:
            # The phase failed after the last checked step. Keep earlier
            # failures, counts and review evidence, without saving logs.
            print(f"{target} {profile} shutdown failed: {type(error).__name__}", flush=True)
            report["failures"].append({"type": "shutdown", "profile": profile,
                                       "reason": "private deployment failed to stop cleanly",
                                       "history": group[-1].name, "step": 0, "obligations": [], "command": None})


def empty_counts():
    return {"passedHistories": 0, "passedSteps": 0, "passingWitnesses": {},
            "failures": [], "sourceReviews": [], "blocked": [], "responseStreams": [],
            "interruptedCommits": [], "publishedExamples": [], "historyTimes": [], "optionalReplies": [],
            "recoveryCounts": [], "awaitData": [], "partitions": [], "compactionAttempts": [],
            "transactionOutcomes": [], "routerSelections": [], "heartbeatSamples": [], "timeoutSamples": [],
            "handshakeDeadlines": [], "selectionDeadlines": [], "transactionDeadlines": [], "gridfsDeadlines": [],
            "streamDeadlines": [], "tailDeadlines": [], "vaultDeadlines": [], "selectionSamples": [],
            "catalogDeadlines": [], "readDeadlines": [], "inheritedBudgets": [], "sessionBudgets": [],
            "poolQueue": [],
            "poolLifetime": [],
            "sessionDisposal": [],
            "monitorLimits": [],
            "socketClock": [],
            "searchCalls": [],
            "poolMessages": [],
            "cmapPrograms": [],
            "srvValidators": [],
            "srvRescans": [],
            "retryOrigins": [],
            "selectionWaiters": [],
            "establishmentLimits": [],
            "scanCooldown": [],
            "foregroundChecks": [],
            "overloadOptions": [],
            "prewriteLabels": [],
            "serviceCertificates": [],
            "replySections": [],
            "poolPreparation": [],
            "sessionIdentities": [],
            "ocspPaths": [],
            "ocspStaples": [],
            "scramReconnects": [],
            "kmipStreams": [],
            "automaticBatches": [],
            "oidcFiles": [],
            "oidcProviders": [],
            "awsConversations": [],
            "awsRefresh": [],
            "traceFacts": [],
            "proxyClients": [],
            "retryBudgets": [], "stalenessSamples": []}


def private_replacement(plan):
    # Even an expected rejection can reach a full copy if its prerequisite
    # is missed. Keep both negative histories in the fast and control suites.
    return contract.long_replacement(plan) or any(
        {"reshape.zone", "reshape.catalog"}.intersection(step.rules) for step in plan.steps)


def mongo_workers(limit=Path("/sys/fs/cgroup/pids.max")):
    """Budget threads for private mongod/mongos groups and the foreground."""
    try:
        quota = int(limit.read_text().strip())
    except (OSError, ValueError):
        # cgroup v2 uses "max" for unlimited. Keep the normal bound
        # when no finite limit is visible in the process namespace.
        return 6
    # Six concurrent two-shard groups exceeded 2,200 tasks during
    # startup. Allow for transient threads and the runner itself.
    return min(6, max(0, (quota - 96) // 424 - 1))


def private_session_group(profile, group):
    return (profile == "replica" and len(group) == 2 and group[0].name == replica.BOOTSTRAP
            and any(step.command in ("killAllSessions", "killAllSessionsByPattern")
                    for step in group[1].steps))


def private_socks_group(profile, group):
    return (profile in ("replica", replica.SECURE) and len(group) == 2
            and group[0].name == replica.SETUPS[profile]
            and type(group[1]) is driver_helpers.Program and group[1].profile == profile
            and group[1].suite == contract.socks_prose.SUITE)


def private_encryption_group(profile, group):
    """An exact deployment pair owns its replica, child processes and local peers."""
    if len(group) != 2 or profile not in (*replica.VAULT_PROFILES, replica.QUERYABLE):
        return False
    setup, plan = group
    expected = queryable.Program if profile == replica.QUERYABLE else key_vault.Program
    return (setup.name == replica.SETUPS[profile] and setup.profile == profile
            and type(plan) is expected and plan.profile == profile)


def process_wide_observation(group):
    """A patched resolver and process-wide log handlers must not see another fixture's sockets."""
    suites = (contract.srv_rescans.SUITE, contract.srv_validators.SUITE, contract.pool_logging.SUITE,
              contract.pool_preparation.SUITE, contract.selection_waiters.SUITE)
    return any(type(plan) is driver_helpers.Program and plan.suite in suites for plan in group)


def private_observer_group(profile, group):
    """These programs use a private deployment and a separate client process per observation."""
    if not group or type(group[-1]) is not driver_helpers.Program or group[-1].profile != profile:
        return False
    plan = group[-1]
    if profile == "standalone":
        return len(group) == 1 and plan.suite in (contract.handshake_helpers.SUITE, contract.metadata_updates.SUITE)
    if profile == fail_points.PROFILE:
        if len(group) != 1:
            return False
        if plan.suite == contract.oidc_providers.SUITE:
            return True
    else:
        setups = {server_routers.PROFILE: server_routers.INIT, server_faults.PROFILE: server_faults.INIT}
        if len(group) != 2 or profile not in setups or group[0].name != setups[profile]:
            return False
    if plan.suite == contract.generic_commands.SUITE:
        return plan.steps[0].request.get("observer") == "node"
    return (plan.suite in (contract.trace_prose.SUITE, contract.trace_fields.SUITE,
                           contract.trace_cursors.SUITE, contract.trace_errors.SUITE, contract.retry_origin.SUITE)
            and plan.steps[0].request.get("observer") == "java")


def evaluate_groups(target, binary, groups, adapter):
    """Overlap isolated deployments while preserving each group's schedule."""
    moves, controls, timers, private, voting = [], [], [], [], []
    exclusive = []
    waits = {"expiry.await", "sampler.purge", *retention.WAITS}
    for i, (profile, group) in enumerate(groups):
        alone = profile in replica.ROUTED and len(group) == 2 and group[0].name == replica.SETUPS[profile]
        if target == "mongodb" and process_wide_observation(group):
            exclusive.append(i)
        elif any(private_replacement(h) for h in group):
            if not alone:
                raise ValueError("long replacement requires a private router")
            # A timed conversion can have an additional range deletion
            # interval. Start those clocks before the other moves.
            if any(contract.long_replacement(h) for h in group):
                moves.append(i)
            else:
                controls.append(i)
        elif (alone or profile in (replica.AUTH_REPLICA, replica.AUTH_SINGLE)
              or (target == "mongodb" and (profile in contract.ocsp_prose.PROFILES
                                           or private_session_group(profile, group)
                                           or private_socks_group(profile, group)
                                           or private_encryption_group(profile, group)
                                           or private_observer_group(profile, group)))):
            private.append(i)
        elif profile == replica.VOTERS:
            voting.append(i)
        elif any(waits.intersection(step.rules) for h in group for step in h.steps):
            timers.append(i)

    results = [empty_counts() for _ in groups]
    timings = [None] * len(groups)

    def evaluate(i):
        profile, group = groups[i]
        start = time.monotonic()
        run_group(target, binary, profile, group, results[i], adapter)
        timings[i] = {"profile": profile, "first": group[0].name, "last": group[-1].name,
                      "histories": len(group), "seconds": round(time.monotonic() - start, 3)}

    def run_voters(indices):
        for i in indices:
            evaluate(i)

    moves.sort(key=lambda i: not any("dedicated.cleanup" in step.rules
                                     for h in groups[i][1] for step in h.steps))
    background = set(moves + controls + timers + private + voting + exclusive)
    # The largest C driver groups each start a process per history. Keep
    # one on the calling thread and let the other independent deployments
    # use bounded workers. Never split a group or change its execution order.
    batches = []
    if target in ("memory", "durable"):
        ordinary = {"standalone", "replica", *replica.ROUTED}
        batches = [i for i, (profile, group) in enumerate(groups)
                   if i not in background and profile in ordinary and len(group) > 1]
        batches.sort(key=lambda i: -sum("api" in h.steps[0].request for h in groups[i][1]))
    batch_first = batches.pop(0) if batches else None
    background.update(batches)
    # Mako hosts the router in the member process. Eight simultaneous
    # five-minute clocks still leave two slots for short deployments.
    # Keep the smaller pool for separate mongos and mongod processes.
    workers = mongo_workers() if target == "mongodb" else 10
    if not workers:
        for i in range(len(groups)):
            evaluate(i)
    else:
        # A temporary SRV resolver rejects even ordinary loopback lookups.
        # Restore it before starting any concurrent readiness probes.
        for i in exclusive:
            evaluate(i)
        with ThreadPoolExecutor(max_workers=workers) as pool:
            futures = [pool.submit(evaluate, i) for i in (*moves, *controls, *timers, *batches)]
            # Bound voting deployments to six data processes in total,
            # including initial elections, without reserving idle workers.
            futures.extend(pool.submit(run_voters, voting[lane::2]) for lane in range(min(2, len(voting))))
            futures.extend(pool.submit(evaluate, i) for i in private)
            if batch_first is not None:
                evaluate(batch_first)
            for i in range(len(groups)):
                if i != batch_first and i not in background:
                    evaluate(i)
            for task in futures:
                task.result()

    # Preserve the order of the plan and count each bootstrap, independent
    # of which deployments finished first.
    summary = empty_counts()
    witnesses = Counter()
    for result in results:
        for field in ("passedHistories", "passedSteps", "failures", "sourceReviews", "blocked", "responseStreams",
                      "interruptedCommits", "publishedExamples", "optionalReplies", "recoveryCounts", "awaitData",
                      "partitions", "compactionAttempts", "transactionOutcomes", "routerSelections",
                      "heartbeatSamples", "timeoutSamples", "handshakeDeadlines", "selectionDeadlines",
                      "transactionDeadlines", "gridfsDeadlines", "streamDeadlines", "tailDeadlines", "vaultDeadlines",
                      "catalogDeadlines", "readDeadlines", "inheritedBudgets", "sessionBudgets",
                      "poolQueue",
                      "poolLifetime",
                      "sessionDisposal",
                      "monitorLimits",
                      "socketClock",
                      "searchCalls",
                      "poolMessages",
                      "cmapPrograms",
                      "srvValidators",
                      "srvRescans",
                      "retryOrigins",
                      "selectionWaiters",
                      "establishmentLimits",
                      "scanCooldown",
                      "foregroundChecks",
                      "overloadOptions",
                      "prewriteLabels",
                      "serviceCertificates",
                      "replySections",
                      "poolPreparation",
                      "sessionIdentities",
                      "ocspPaths",
                      "ocspStaples",
                      "scramReconnects",
                      "kmipStreams",
                      "automaticBatches",
                      "oidcFiles",
                      "oidcProviders",
                      "awsConversations",
                      "awsRefresh",
                      "traceFacts",
                      "proxyClients",
                      "retryBudgets", "selectionSamples", "stalenessSamples"):
            summary[field] += result[field]
        witnesses.update(result["passingWitnesses"])
    summary["passingWitnesses"] = dict(witnesses)
    summary["deploymentTimes"] = timings
    # Timings are diagnostics only. Retain no request fields or responses.
    del summary["historyTimes"]
    summary["slowestHistories"] = sorted(
        (item for result in results for item in result["historyTimes"]), key=lambda x: -x["seconds"])[:20]
    return summary


def verify_runtime(adapter):
    plan, = contract.local_cases()[contract.driver_runtime.SUITE]
    hashes = contract_export.verify([(None, plan, ())])
    try:
        results = driver.invoke_runtime(adapter, plan)
        for step, actual in zip(plan.steps, results, strict=True):
            check(step.expect, actual, {}, step.request["api"])
    except Violation as error:
        raise ValueError(f"libmongoc runtime precondition failed: {error}") from error
    return {"history": plan.name, "historySHA256": hashes[plan.name],
            "libmongoc": C_DRIVER["version"], "calls": len(plan.steps)}


def run(args):
    if args.suite == "core-v1" and args.target in ("memory", "durable") and not args.case:
        import implementation_v1
        code, path = evaluate(args, return_path=True)
        if code in (0, 3):
            audit = implementation_v1.audit(path, args.target)
            print(f"V1 {audit['verdict']}, {sum(audit['passedBehaviors'].values())} behaviors, "
                  f"{len(audit['pendingDurable'])} pending durable checks")
            return
        raise SystemExit(code)
    code = evaluate(args)
    if code:
        raise SystemExit(code)


def evaluate(args, checked=None, *, return_path=False):
    scheduled_at = datetime.now(timezone.utc).isoformat()
    version = contract.contract_id()
    harness = contract.harness_id()
    if checked is not None and checked != (version, harness):
        raise RuntimeError("specification or harness changed between MongoDB suites")
    plans = selected(args.suite, args.case)
    if args.suite in (*contract.PRIVATE_SUITES, *contract.OBSERVER_SUITES) and args.target != "mongodb":
        raise ValueError(f"{args.suite} requires a private MongoDB replica fixture")
    excluded = []
    if args.target != "mongodb":
        excluded = [p.name for p in plans if p.profile == replica.CANDIDATE]
        plans = [p for p in plans if p.profile != replica.CANDIDATE]
        if excluded and not plans:
            raise ValueError("shard admission requires the private MongoDB role-change fixture")
    if args.target == "memory":
        excluded.extend(p.name for p in plans if p.profile == replica.VOTERS
                        or any(getattr(s, "reopen_before", False) or type(s) is outage.RestoreData for s in p.steps))
        plans = [p for p in plans if p.name not in excluded]
        if not plans or excluded and all(p.name in replica.SETUPS.values() for p in plans):
            raise ValueError("recovery and three-voter histories require a persistent target")
    groups = list(deployments(plans))
    scheduled = [plan for _, group in groups for plan in group]
    hashes = contract_export.verify((None, plan, ()) for plan in plans)
    if {id(h) for h in plans} != {id(h) for h in scheduled}:
        raise ValueError("scheduler changed the verified selection")
    mandatory_reviews = contract.mandatory_reviews(plans, contract.rulebook())
    report = {
        "target": args.target, "suite": args.suite,
        "offlineChecks": args.offline_checks,
        "selectionUTC": scheduled_at, "wholeSuite": args.case is None,
        "specSHA256": version, "harnessSHA256": harness, "timeUTC": datetime.now(timezone.utc).isoformat(),
        "histories": len(scheduled), "steps": sum(len(h.steps) for h in scheduled),
        "historySHA256": hashes,
        "additionalReplicaBootstraps": len(scheduled) - len(plans),
        "inapplicable": excluded,
        "mandatoryReviews": mandatory_reviews,
        "deploymentHistories": dict(Counter(p.profile for p in scheduled)),
    }
    if args.suite == "core-v1" and args.target != "mongodb":
        import implementation_v1
        report["implementationSHA256"] = implementation_v1.source_id()
    with tempfile.TemporaryDirectory(prefix="mongo-driver-") as tools:
        binary = targets.binary_for(args.target, args.offline)
        if args.target != "mongodb":
            binary = targets.freeze_executable(binary, Path(tools))
        report["binarySHA256"] = targets.binary_id(binary)
        if any(plan.profile in server_routers.ROUTED or plan.name in (
                reshard_recovery.NAME, ddl_backup.NAME, routed_isolation.NAME, session_preference.INIT)
               for plan in plans):
            router = targets.mongodb_binary(args.offline, "mongos") if args.target == "mongodb" else binary
            report["routerBinarySHA256"] = targets.binary_id(router)
        if any(type(h) in (pool_events.Program, driver_helpers.Program) for h in plans):
            import pool_target
            identity = "helperDriver" if args.suite == driver_helpers.SUITE else "poolObserver"
            report[identity] = pool_target.prepare(args.offline)
        adapter = None
        if contract.native_required(plans):
            encryption = contract.encryption_required(plans)
            if encryption:
                import vault_build
                adapter = driver.compile_adapter(tools, args.offline, encryption=True)
                report["vaultDriverSHA256"] = targets.binary_id(adapter)
                report.update(vault_build.identities())
                report["libmongocryptVersion"] = vault_build.LIB["version"]
            else:
                adapter = driver.compile_adapter(tools, args.offline)
                report["driverSHA256"] = targets.binary_id(adapter)
            report["driverRuntime"] = verify_runtime(adapter)
        shell = rust = legacy = None
        if any(type(s) is shard_analysis.Analyze for h in plans for s in h.steps):
            shell = shell_client.prepare(tools, args.offline)
            report["shellSHA256"] = targets.binary_id(shell)
            report["shellVersion"] = shell_client.RELEASE["version"]
        if any(driver_helpers.RUST.intersection(h.steps[0].rules) for h in plans):
            rust = rust_observer.prepare(tools, args.offline)
            report["rustDriverSHA256"] = targets.binary_id(rust)
            report["rustDriverVersion"] = rust_observer.VERSION
        if any(driver_helpers.MAP_CONCERN in h.steps[0].rules for h in plans):
            legacy = map_observer.prepare(tools, args.offline)
            report["mapHelperSHA256"] = targets.binary_id(legacy)
            report["mapHelperVersion"] = map_observer.RELEASE["version"]
        node = None
        if any(type(h) is driver_helpers.Program and h.steps[0].request.get("observer") == "node" for h in plans):
            import node_observer
            node = node_observer.prepare(tools, args.offline)
            report["nodeObserver"] = node_observer.identity()
            report["nodeRuntimeSHA256"] = targets.binary_id(node)
            if any(type(h) is driver_helpers.Program and h.steps[0].request.get("keyVault") for h in plans):
                import node_encryption
                report.update(node_encryption.prepare(node, args.offline))
        java = None
        if any(type(h) is driver_helpers.Program and h.steps[0].request.get("observer") == "java" for h in plans):
            import java_observer
            java = java_observer.prepare(tools, args.offline)
            report["javaObserver"] = java_observer.identity()
            report["javaRuntimeSHA256"] = targets.binary_id(java)
            if any(getattr(h, "suite", None) == contract.socks_prose.SUITE for h in plans):
                import socks_target
                report["socksFixtureSHA256"] = socks_target.prepare(java, args.offline)
        if shell or rust or legacy or node or java:
            adapter = Adapters(adapter, shell, rust, legacy, node, java)
        report["liveUTC"] = datetime.now(timezone.utc).isoformat()
        start = time.monotonic()
        with ExitStack() as guards:
            if args.suite in (auth_monitor.SUITE, contract.timeout_auth.SUITE):
                import logging
                from auth_monitor_target import protect_background_log
                logger = logging.getLogger("pymongo.client")
                logger.addFilter(protect_background_log)
                guards.callback(logger.removeFilter, protect_background_log)
            report.update(evaluate_groups(args.target, binary, groups, adapter))
    report["secondsIncludingStartup"] = round(time.monotonic() - start, 3)
    if "implementationSHA256" in report and report["implementationSHA256"] != implementation_v1.source_id():
        raise RuntimeError("implementation changed during the run")
    if version != contract.contract_id():
        raise RuntimeError("specification changed during the run")
    if harness != contract.harness_id():
        raise RuntimeError("harness changed during the run")
    print(f"{args.target} {report['passedHistories']}/{len(scheduled)} histories, "
          f"{report['passedSteps']}/{report['steps']} steps in {report['secondsIncludingStartup']} s")
    import review_ledger
    registry = contract.rulebook()
    review_ledger.audit(registry)
    reviews, published = review_ledger.split(report["sourceReviews"], registry)
    report["sourceReviews"] = reviews
    report["publishedChecks"] = published
    different = [p for p in published if not p["matched"]]
    if published:
        print(f"Independent source predictions matched {len(published) - len(different)}/{len(published)} checks.")
    examples = example_verdict(scheduled, report)
    if examples:
        report["publishedExampleVerdict"] = examples
        results = report["publishedExamples"]
        matched = sum(r["matched"] for r in results)
        print(f"Published examples {examples}, {matched}/{len(results)} exact among checked assertions.")
        for result in results:
            if not result["matched"]:
                print(f"Permitted API result differs from {result['suite']}#{result['path']}.")
    report["verdict"] = ("failed" if report["failures"] else
                         "source-review" if reviews or mandatory_reviews or examples == "different" else
                         "public-difference" if different else "passed")
    for key in mandatory_reviews:
        print(f"Mandatory rule {key} remains under source review. No clean verdict.")
    for rule in sorted({entry["rule"] for entry in reviews}):
        checks = [entry for entry in reviews if entry["rule"] == rule]
        n = sum(entry["matched"] for entry in checks)
        print(f"Unresolved source rule {rule} matched {n}/{len(checks)} checks. No clean verdict.")
    path = record(report)
    code = 1 if report["failures"] else 3 if report["verdict"] != "passed" else 0
    return (code, path) if return_path else code
