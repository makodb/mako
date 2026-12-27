"""Compile the C adapter and exercise a history through private libmongoc clients."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from copy import deepcopy
from dataclasses import replace
from functools import cache
from pathlib import Path
import select
import shlex
import socket
import subprocess
import tempfile
import time
from urllib.parse import quote

import bsoncodec
import session_retirement
from mongo80 import session_retire
import build_driver
import vault_build
from mongo80 import adaptive_retries, retry_members, router_retries
from mongo80 import stream_members, stream_routed, stream_router_faults
from mongo80 import key_vault, maintenance, oidc, queryable, stream_expired, stream_initial
import client_frames
from mongo80 import handshake_env
from mongo80 import handshake_mechanisms
from mongo80 import log_output
import loss
import monitor_relay
from mongo80 import monitor_recovery, primary_change, runner_callbacks, runner_cases, runner_sensitive, runner_sessions
from mongo80.client import ClientHistory
from mongo80 import certificate_users, client_errors, database_api, descriptions, preferred_output, replica
from mongo80 import server_discovery, server_faults, server_recovery, server_retries, server_routers
from mongo80 import grid_retries, monitored_batches, private_logs, transaction_faults, transaction_writes
from mongo80 import heartbeat_modes, heartbeat_outage, ordinary_connection, selection_logs, topology_events, topology_logs
from mongo80 import session_methods
from mongo80 import transaction_selection, distinct_priming
from mongo80 import session_fork, session_preference, session_reuse
from mongo80 import pool_settings, socket_timeouts, topology_snapshots
from mongo80 import cursor_outage_client
from mongo80 import isolation_client, monitored_interrupt, router_cache
from mongo80.terms import FreshPassword, Violation
from sources import HOME


class MalformedReply(ValueError):
    """The adapter stream failed while decoding a specific C call."""

    def __init__(self, index, reason, *, complete=False):
        self.index = index
        self.complete = complete
        super().__init__(f"malformed C adapter output for call {index}: {reason}")


TRACE_ADAPTER = "driver-uri-trace"


def adapter_env(binary):
    if isinstance(binary, (str, Path)) and Path(binary).name == TRACE_ADAPTER:
        return build_driver.env(trace=True)
    if isinstance(binary, (str, Path)) and Path(binary).name == vault_build.ADAPTER:
        return vault_build.env()
    return build_driver.env()


def compile_adapter(directory, offline, *, encryption=False, trace=False, dns=False, live_dns=False):
    if live_dns and (dns or trace or encryption):
        raise ValueError("live discovery requires its own C observer")
    if dns and (trace or encryption):
        raise ValueError("DNS observer requires the ordinary driver")
    if trace and encryption:
        raise ValueError("the URI trace adapter has no encryption library")
    build = vault_build if encryption else build_driver
    options = {"trace": True} if trace else {}
    build.build(offline, **options)
    env = build.env(**options)

    packages = [build_driver.PKG]
    if encryption:
        packages.append("libmongocrypt")

    def flags(option):
        return shlex.split(subprocess.check_output(
            ["pkg-config", option, *packages], env=env, text=True))

    cflags = ["-std=c11", "-D_POSIX_C_SOURCE=200809L", "-Wall", "-Wextra", "-Werror",
              "-pthread", *flags("--cflags")]
    binary = Path(directory) / (vault_build.ADAPTER if encryption else TRACE_ADAPTER if trace else "driver")
    sources = [
        HOME / "driver.c", HOME / "driver_bulk.c", HOME / "driver_session.c", HOME / "driver_stream.c",
        HOME / "driver_bulk_handles.c", HOME / "driver_collection_bulk.c", HOME / "driver_apm.c",
        HOME / "driver_logging.c", HOME / "driver_pool.c", HOME / "driver_runtime.c", HOME / "driver_bson_time.c",
        HOME / "driver_bson_vectors.c",
        HOME / "driver_bson_prose.c",
        HOME / "driver_bson_corpus.c",
        HOME / "driver_namespace.c",
        HOME / "driver_cursor.c", HOME / "driver_catalog.c", HOME / "driver_grid.c", HOME / "driver_copy.c",
        HOME / "driver_grid_files.c", HOME / "driver_grid_partial.c", HOME / "driver_uri.c",
        HOME / "driver_oidc.c", HOME / "driver_library.c", HOME / "driver_options.c",
        HOME / "driver_uri_options.c", HOME / "driver_socket.c",
        HOME / "driver_description.c", HOME / "driver_settings.c", HOME / "driver_policy.c",
        HOME / "driver_owner.c", HOME / "driver_modify.c", HOME / "driver_txn_opts.c", HOME / "driver_callback.c",
        HOME / "driver_command.c", HOME / "driver_selection.c",
        HOME / "driver_discovery.c",
    ]
    if encryption:
        cflags.append("-DMONGODB_ENCRYPTION_ADAPTER")
        sources.extend((HOME / "driver_vault.c", HOME / "driver_batch.c", HOME / "driver_spawn.c",
                        HOME / "driver_kms.c"))
    # The temporary build is private to this invocation. Keep the link
    # order stable even when translation units finish out of order.
    with tempfile.TemporaryDirectory(dir=directory) as work:
        # Use the pinned source headers for session, server selection and DNS test hooks.
        source_root = build_driver.driver_source(work, offline) / "src"
        test_headers = ["-isystem", source_root / "libmongoc/src", "-isystem", source_root / "common/src"]
        config = (source_root / "common/src/common-config.h.in").read_text()
        (Path(work) / "common-config.h").write_text(config.replace("@MONGOC_ENABLE_DEBUG_ASSERTIONS@", "0"))

        def compile_unit(source):
            obj = Path(work) / source.with_suffix(".o").name
            extra = test_headers if source.name in ("driver_callback.c", "driver_uri.c") else ()
            if source.name in ("driver_selection.c", "driver_discovery.c"):
                extra = [*test_headers, "-isystem", work]
            subprocess.run(["cc", *cflags, *extra, "-c", source, "-o", obj], check=True, env=env)
            return obj

        with ThreadPoolExecutor(max_workers=4) as pool:
            objects = list(pool.map(compile_unit, sources))
        subprocess.run(["cc", "-pthread", *objects, "-o", binary, *flags("--libs")], check=True, env=env)
        if dns or live_dns:
            # The live executable contains no mock resolver.
            source = "dns_live.c" if live_dns else "dns_observer.c"
            name = "driver-live-dns" if live_dns else "driver-dns"
            subprocess.run(["cc", *cflags, *test_headers, "-isystem", work, HOME / source,
                            "-o", binary.with_name(name), *flags("--libs")], check=True, env=env)
    return binary


def concern_position(plan):
    """Count matching requests before the designated event, including setup."""
    (index, call), = ((i, s) for i, s in enumerate(plan.steps) if "injectConcern" in s.request)
    offset = call.request.get("concernEvent", 0)
    events = call.expect.fields["events"]
    if (type(offset) is not int or not 0 <= offset < len(events)
            or events[offset]["name"] != call.command):
        raise ValueError("write concern must designate a monitored command")
    previous = [e for s in plan.steps[:index] for e in s.expect.fields["events"]]
    skip = sum(e["name"] == call.command for e in previous + events[:offset])
    return index, call, skip


def attempt_position(plan, key="writeFaults"):
    (index, call), = ((i, s) for i, s in enumerate(plan.steps) if key in s.request)
    prefix = [e["name"] for s in plan.steps[:index] for e in s.expect.fields["events"]]
    names = [e["name"] for e in call.expect.fields["events"]]
    return index, loss.Attempts(prefix, names, call.request[key], overload=key == "overloadFaults")


def watch_batches(observation):
    """Keep the raw prefix and pair each prior batch with its next request."""
    starts = observation["events"]
    batches = observation.pop("batches")
    if not batches or not any(start["name"] == "aggregate" for start in starts):
        observation["unmatchedBatches"] = batches
        return
    end = next(i for i, e in enumerate(starts, 1) if e["name"] == "aggregate")
    if len(starts) - end != len(batches) - 1:
        raise ValueError("unmatched watch continuation")
    observation.update(events=starts[:end], resumedCursor=batches[0].get("id"),
                       emptyBatches=[{"batch": batch, "continuation": event} for batch, event in
                                     zip(batches[:-1], starts[end:], strict=True)],
                       deliveredBatch=batches[-1])


def watch_series(iterations, applied=None):
    """Project callbacks by public iteration and by successful batch.

    With a batch limit of one every iteration ends at its returned
    document. A resumed aggregate can itself return an empty batch.
    """
    # A server-installed fault has no relay receipt. Count the observed
    # aggregate attempts and let the contract check the exact trace.
    count = len(applied) if applied is not None else sum(
        event["name"] == "aggregate" for item in iterations for event in item["events"])
    trace = []
    for result in iterations:
        batches = result.pop("batches")
        if not batches:
            return  # Keep the incomplete observation for the usual verdict.
        starts = result["events"]
        result.update(priorCounts=[b["count"] for b in batches[:-1]], lastCount=batches[-1]["count"],
                      position=batches[-1].get("postBatchResumeToken"))
        for batch in batches:
            if len(trace) < count:
                end = next((i for i, event in enumerate(starts, 1) if event["name"] == "aggregate"), 0)
            else:
                end = 1
            trace.append({"events": starts[:end], "batch": {k: v for k, v in batch.items() if k != "count"}})
            starts = starts[end:]
        result["events"] = starts
    iterations[-1].update(reopens=trace[:count], tail=trace[count:])
    if applied is not None:
        iterations[-1]["watchApplied"] = applied


def runner_observations(plan, results):
    """Apply a runner's event scope to actual observations after setup."""
    if plan.event_limit is not None:
        remaining = plan.event_limit
        for result in results[1:]:
            result["events"] = result["events"][:remaining]
            remaining -= len(result["events"])
    if plan.store is not None:
        target = results[-2]
        names = {name.lower() for name in plan.event_types}
        copied = [deepcopy(event) for event in target["callbacks"]
                  if "command" + event["phase"].lower() + "event" in names]
        target["eventEntities"] = {plan.store: copied}
    return results


def greeting_events(callbacks, setting):
    """Apply entity-map.c's greeting filter to the actual callback payloads."""
    events = []
    for cb in callbacks:
        phase = cb["phase"]
        field = {"started": "command", "succeeded": "reply"}[phase]
        prefix = "mongoc_apm_command_" + phase + "_get_"
        name = cb["calls"][prefix + "command_name"]
        body = cb["calls"][prefix + field]
        if name.lower() not in ("hello", "ismaster") or type(body) is not dict:
            raise ValueError("expected greeting callback")
        if setting is True or body and "speculativeAuthenticate" not in body:
            events.append({"command" + phase.title() + "Event": {"commandName": name, field: body}})
    return events


def invoke_runtime(binary, plan):
    from contract_export import canonical, term
    from mongo80 import driver_runtime
    from sources import C_DRIVER
    expected = driver_runtime.program(C_DRIVER["version"])
    if canonical(term(plan)) != canonical(term(expected)):
        raise ValueError("unregistered C driver runtime program")
    return _invoke_direct(binary, expected, "--driver-runtime", "driver runtime")


@cache
def _library_inputs():
    from contract_export import canonical, term
    from mongo80 import description_times, discovery_phases, discovery_roles, library, server_choice
    import sources
    programs = [*library.histories(), *server_choice.histories(sources.rows("selection_fixtures")),
                *description_times.histories(),
                *discovery_phases.histories(sources.rows("discovery_fixtures")),
                *discovery_roles.histories(sources.rows("discovery_fixtures"))]
    return {p.name: (p, canonical(term(p))) for p in programs}


def invoke_library(binary, plan):
    from contract_export import canonical, term
    expected = _library_inputs().get(plan.name)
    if expected is None or canonical(term(plan)) != expected[1] or canonical(term(expected[0])) != expected[1]:
        raise ValueError("unregistered library program")
    with tempfile.TemporaryDirectory() as work:
        return _invoke_direct(Path(binary).resolve(), expected[0], "--library", "library adapter", cwd=work)


@cache
def _corpus_inputs():
    from contract_export import canonical, term
    from mongo80 import bson_corpus
    import sources
    return {p.name: (p, canonical(term(p))) for p in bson_corpus.histories(sources.rows("bson_corpus"))}


def invoke_bson_corpus(binary, plan):
    from contract_export import canonical, term
    from mongo80 import bson_corpus
    expected = _corpus_inputs().get(plan.name)
    if expected is None or canonical(term(plan)) != expected[1] or canonical(term(expected[0])) != expected[1]:
        raise ValueError("unregistered BSON corpus program")
    results = _invoke_direct(binary, expected[0], "--bson-corpus", "libbson corpus")
    value = results[0]["value"]
    if type(value.get("json")) is str:
        try:
            value["json"] = bson_corpus.json_value(value["json"])
        except ValueError:
            value["json"] = None
    return results


@cache
def _prose_inputs():
    from contract_export import canonical, term
    from mongo80 import bson_prose, dbrefs, decimal_inputs, uuid_binary
    import sources
    programs = [*bson_prose.histories(), *dbrefs.validations(sources.rows("dbref_validation")), *uuid_binary.local()]
    programs.extend(decimal_inputs.local(sources.rows("bson_corpus")))
    return {p.name: (p, canonical(term(p))) for p in programs}


def invoke_bson_prose(binary, plan):
    from contract_export import canonical, term
    import extended_cases
    expected = _prose_inputs().get(plan.name)
    if expected is None or canonical(term(plan)) != expected[1] or canonical(term(expected[0])) != expected[1]:
        raise ValueError("unregistered libbson prose program")
    actual = extended_cases.prepare(expected[0])
    results = _invoke_direct(binary, actual, "--bson-prose", "libbson prose")
    for step, row in zip(expected[0].steps, results, strict=True):
        extended_cases.project(step.request, row)
    return results


def invoke_bson_vectors(binary, plan):
    import contract
    from contract_export import canonical, term
    expected = next((p for p in contract.local_cases()[contract.vector_views.SUITE] if p.name == plan.name), None)
    if expected is None or canonical(term(plan)) != canonical(term(expected)):
        raise ValueError("unregistered libbson vector program")
    return _invoke_direct(binary, expected, "--bson-vectors", "libbson vectors")


def invoke_bson_time(binary, plan):
    import contract
    from contract_export import canonical, term
    expected = next((p for p in contract.local_cases()[contract.bson_time.SUITE] if p.name == plan.name), None)
    if expected is None or canonical(term(plan)) != canonical(term(expected)):
        raise ValueError("unregistered libbson time program")
    # One complete 24-bit counter cycle requires 16,777,217 public calls.
    if expected.name == "bson-objectid-cycle":
        return _invoke_direct(binary, expected, "--bson-time", "libbson time", timeout=60)
    return _invoke_direct(binary, expected, "--bson-time", "libbson time")


def invoke_log_settings(binary, plan):
    from contract_export import canonical, term
    from mongo80 import log_settings
    expected = next((p for p in log_settings.histories() if p.name == plan.name), None)
    if expected is None or canonical(term(expected)) != canonical(term(plan)):
        raise ValueError("unregistered C log settings")
    env = {k: v for k, v in build_driver.env().items() if not k.startswith("MONGODB_LOG_")}
    env.update(expected.environment)
    return _invoke_direct(binary, expected, "--log-settings", "C log settings", env=env)


def dns_programs():
    import contract
    return (p for key in (contract.dns_seeds.SUITE, contract.dns_seeds.ORDER,
                          contract.dns_poll.SUITE, contract.dns_public.SUITE)
            for p in contract.local_cases()[key])


def invoke_dns(binary, plan):
    from contract_export import canonical, term
    expected = next((p for p in dns_programs() if p.name == plan.name), None)
    if expected is None or canonical(term(expected)) != canonical(term(plan)):
        raise ValueError("unregistered DNS program")
    return _invoke_direct(Path(binary).with_name("driver-dns"), expected, "--mock", "DNS observer")


def invoke_dns_srv(binary, plan):
    import sources
    from contract_export import canonical, term
    from mongo80 import dns_srv
    programs = dns_srv.histories(sources.rows("srv_hosts"))
    expected = next((p for p in programs if p.name == plan.name), None)
    if expected is None or canonical(term(plan)) != canonical(term(expected)):
        raise ValueError("unregistered SRV program")
    return _invoke_direct(binary, expected, "--dns-srv", "SRV observer")


def invoke_dns_txt(binary, plan):
    from contract_export import canonical, term
    from mongo80 import dns_txt
    expected = next((p for p in dns_txt.histories() if p.name == plan.name), None)
    if expected is None or canonical(term(plan)) != canonical(term(expected)):
        raise ValueError("unregistered TXT program")
    return _invoke_direct(binary, expected, "--dns-txt", "TXT observer")


def invoke_uri_disclosure(binary, plan):
    import sources
    from contract_export import canonical, term
    from mongo80 import uri_disclosure
    programs = uri_disclosure.registered(sources.rows("uri_disclosure"))
    expected = next((p for p in programs if p.name == plan.name), None)
    if expected is None or canonical(term(plan)) != canonical(term(expected)):
        raise ValueError("unregistered URI disclosure program")
    return _invoke_direct(binary, expected, "--uri-disclosure", "URI disclosure observer")


def invoke_uri_prose(binary, plan):
    from contract_export import canonical, term
    from mongo80 import uri_prose
    expected = next((p for p in uri_prose.histories() if p.name == plan.name), None)
    if expected is None or canonical(term(plan)) != canonical(term(expected)):
        raise ValueError("unregistered URI prose program")
    return _invoke_direct(binary, expected, "--uri-prose", "URI sentinel observer")


def invoke_parser(binary, plan):
    """The parser mode has no clients, sockets, or URI argument."""
    import contract
    from contract_export import canonical, term
    from mongo80 import uri_release
    suites = (contract.uri_parser.SUITE, uri_release.SUITE, contract.uri_controls.SUITE,
              contract.uri_settings.SUITE, contract.uri_typed.SUITE, contract.public_suffix.SUITE)
    allowed = next((p for suite in suites for p in contract.local_cases()[suite] if p.name == plan.name), None)
    if plan != allowed or canonical(term(plan)) != canonical(term(allowed)):
        raise ValueError("unregistered local URI program")
    return _invoke_direct(binary, plan, "--parse-uri", "URI parser")


def invoke_sockets(binary, plan):
    from mongo80 import socket_calls
    if plan not in socket_calls.histories():
        raise ValueError("unregistered loopback socket program")
    return _invoke_direct(binary, plan, "--socket-pair", "socket adapter")


def invoke_tls(binary, plan):
    from contract_export import canonical, term
    from mongo80 import tls_streams
    import transport
    registered = next((p for p in tls_streams.histories() if p.name == plan.name), None)
    if registered is None or canonical(term(registered)) != canonical(term(plan)):
        raise ValueError("unregistered TLS stream program")
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory) / "transport"
        transport.issue(root, client=True)
        if any(s.request.get("untrusted") for s in registered.steps):
            transport.issue(root / "other")
        return _invoke_direct(Path(binary).resolve(), registered, "--tls-pair", "TLS stream adapter", cwd=root)


def _invoke_direct(binary, plan, mode, label, *, cwd=None, env=None, timeout=10):
    try:
        result = subprocess.run([binary, mode], env=adapter_env(binary) if env is None else env,
                                input=b"".join(inputs(plan)),
                                capture_output=True, timeout=timeout, **({"cwd": cwd} if cwd else {}))
    except subprocess.TimeoutExpired as error:
        raise ValueError(f"{label} did not finish") from error
    if result.returncode:
        raise ValueError(f"{label} exited {result.returncode}")
    return decode_results(result.stdout, len(plan.steps))


def invoke_local(binary, plan):
    # Never accept. A queued connection remains visible even if the
    # application closes the socket before we inspect the listener.
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen(1)
        try:
            return invoke(binary, listener.getsockname()[1], plan)
        finally:
            if select.select([listener], [], [], 0)[0]:
                raise Violation("local driver call attempted to connect")


def observe(binary, port, plan):
    from contract import discovery_program
    from mongo80 import session_heartbeat, session_support, monitor_progress
    if type(plan) is monitor_progress.Progress:
        import monitor_progress_target
        return monitor_progress_target.observe(binary, port, plan)
    if plan.name.startswith(session_support.PREFIX) or any("probeUnsupported" in s.request for s in plan.steps):
        import session_support_target
        return session_support_target.observe(binary, port, plan)
    if plan.name.startswith(session_heartbeat.PREFIX):
        import session_heartbeat_target
        return session_heartbeat_target.observe(binary, port, plan)
    if type(plan) is oidc.Program:
        import oidc_target
        return oidc_target.observe(binary, port, plan)
    if discovery_program(plan):
        if type(port) is not int or not 0 < port < 65536:
            raise ValueError("discovery callback checks need one private port")
        interrupts = [i for i, s in enumerate(plan.steps) if s.request.get("closeHello")]
        if not interrupts:
            return invoke(binary, port, plan)
        index, = interrupts
        with loss.discard_first(port, "hello", before=True) as relay:
            observations = invoke(binary, relay.server_address[1], plan)
        observations[index]["closedHello"] = relay.closed_request == "hello"
        return observations
    handoff = plan.profile == replica.SHARD_ROUTERS
    if handoff or any("transferFaults" in s.request or "disableFirstRouter" in s.request for s in plan.steps):
        from contract import handoff_cases, transfer_cases
        if plan not in (handoff_cases() if handoff else transfer_cases()):
            raise ValueError("unreviewed transfer interruption")
        # Do not consume the explicit session's initial transaction number
        # through implicit sessions used by database or seed setup.
        start, = [i for i, s in enumerate(plan.steps) if s.request["api"] == "mongoc_client_start_session"]
        setup = ClientHistory(plan.name, plan.steps[:start], profile=plan.profile)
        app = replace(plan, steps=plan.steps[start:])
        (index, call), = [(i, s) for i, s in enumerate(app.steps) if "transferFaults" in s.request]
        if handoff:
            if call.request.get("disableFirstRouter") is not True:
                raise ValueError("missing transfer handoff control")
            attempts = loss.RouterOutage(port, call.request["transferFaults"])
            results = invoke(binary, port, setup)
            with loss.discard_first(port[0], "", attempts=attempts) as first, \
                    loss.discard_first(port[1], "", attempts=attempts) as second:
                application = invoke(binary, (first.server_address[1], second.server_address[1]), app)
            application[index]["commitRoutes"] = attempts.routes
        else:
            attempts = loss.Attempts([], [call.command] * 2, call.request["transferFaults"], commit=True)
            results = invoke(binary, port, setup)
            with loss.discard_first(port, "", attempts=attempts) as relay:
                application = invoke(binary, relay.server_address[1], app)
        application[index]["transferApplied"] = attempts.applied
        application[index]["hiddenCommits"] = attempts.replies
        return [*results, *application]
    if type(plan) is server_faults.Native:
        if any(server_recovery.CHECKOUT in s.rules for s in plan.steps):
            if (not server_discovery.matches(plan)
                    or plan != server_recovery.compile_program(plan.suite, plan.index)):
                raise ValueError("unreviewed polling checkout")
            source = server_recovery.CASES[plan.suite, plan.index]
            with monitor_relay.observe(port, source, passive=True) as relay:
                observations = invoke(binary, relay.server_address[1], plan, rtt=relay.rtt)
            snapshot, = (value for step, value in zip(plan.steps, observations, strict=True)
                         if step.request.get("snapshotMonitor"))
            snapshot.update(accepted=relay.accepted, rttPoll=relay.rtt.is_set())
            return observations
        observations = invoke(binary, port, plan)
        series = []
        for call, result in zip(plan.steps, observations, strict=True):
            if "watchSeries" in call.request:
                series.append(result)
            elif "observeResume" in call.request:
                watch_batches(result)
        if series:
            watch_series(series)
        return observations
    if type(plan) is pool_settings.PoolHistory and plan == pool_settings.metadata(borrow=False):
        return invoke_local(binary, plan)
    if any(runner_cases.NO_CHECKOUT in s.rules for s in plan.steps):
        if plan != runner_cases.idle_pool():
            raise ValueError("unreviewed idle pool")
        return invoke_local(binary, plan)
    if type(plan) is runner_sensitive.Program:
        if plan not in runner_sensitive.histories():
            raise ValueError("unreviewed greeting program")
        results = []
        for i, setting in enumerate(plan.settings):
            start = i * plan.width
            app = ClientHistory(plan.name, plan.steps[start:start + plan.width])
            segment = invoke(binary, port, app)
            for step, output in zip(app.steps, segment, strict=True):
                if step.request.get("observeApm"):
                    output["observed"] = {f"client{i}": greeting_events(output["callbacks"], setting)}
            results.extend(segment)
        return results
    if type(plan) is runner_sessions.Program:
        if plan not in runner_sessions.histories():
            raise ValueError("unreviewed session lifetime")
        # Do not consume the application's first transaction number on setup.
        first, = invoke(binary, port, ClientHistory(plan.name, plan.steps[:1], profile=plan.profile))
        app = replace(plan, steps=plan.steps[1:-1])
        interrupted = [i for i, s in enumerate(app.steps) if s.request.get("interruptSession")]
        if interrupted:
            index, = interrupted
            with loss.discard_first(port, "insert", before=True) as relay:
                observations = invoke(binary, relay.server_address[1], app)
            observations[index]["interruptedCommand"] = relay.closed_request
        else:
            observations = invoke(binary, port, app)
        last, = invoke(binary, port, ClientHistory(plan.name, plan.steps[-1:], profile=plan.profile))
        return [first, *observations, last]
    if type(plan) is runner_cases.Program:
        if plan not in runner_cases.histories():
            raise ValueError("unreviewed runner operation")
        return runner_observations(plan, invoke(binary, port, plan))
    if type(plan) is primary_change.Election:
        if plan not in primary_change.histories():
            raise ValueError("unreviewed primary change")
        first, = invoke(binary, port, ClientHistory(plan.name, plan.steps[:1], profile=plan.profile))
        results = invoke(binary, port, plan)
        last, = invoke(binary, port, ClientHistory(plan.name, plan.steps[-1:], profile=plan.profile))
        return [first, *results, last]
    if type(plan) is monitor_recovery.Recovery:
        if plan not in monitor_recovery.histories():
            raise ValueError("unreviewed monitor recovery")
        first, = invoke(binary, port, ClientHistory(plan.name, plan.steps[:1], profile=plan.profile))
        with monitor_relay.observe(port, plan) as relay:
            observed = invoke(binary, relay.server_address[1], plan, rtt=relay.rtt if plan.checkout else None)
        snapshot, = (value for step, value in zip(plan.steps[1:-1], observed, strict=True)
                     if step.request.get("snapshotMonitor"))
        faults = [relay.applied[key] for key in sorted(relay.applied)]
        if plan.intercept:
            snapshot.update(applicationFaults=faults, operations=relay.operations)
            if relay.barrier is not None:
                snapshot["overlap"] = relay.overlap.is_set()
            if relay.cancel is not None:
                snapshot["cancelledBeforeRetry"] = relay.cancel.before_retry
        else:
            snapshot.update(greetingFaults=faults, writeConnections=relay.writes)
        if plan.checkout:
            snapshot["accepted"] = relay.accepted
            snapshot["rttPoll"] = relay.rtt.is_set()
        last, = invoke(binary, port, ClientHistory(plan.name, plan.steps[-1:], profile=plan.profile))
        return [first, *observed, last]
    if type(plan) is ordinary_connection.Connection:
        from mongo80 import balanced
        if plan not in (*ordinary_connection.histories(), balanced.client()):
            raise ValueError("unreviewed load balancing client")
        with client_frames.observe(port, balance=True, service=plan.profile == replica.BALANCED) as relay:
            batch = invoke(binary, relay.server_address[1], plan)
        if plan.profile == replica.BALANCED:
            batch[-2] = {**batch[-2], "greetings": relay.handshakes}
            batch[-1] = {**batch[-1], "pings": relay.requests}
            return batch
        result, = batch
        return [{**result, "greetings": relay.handshakes, "pings": relay.requests}]
    if any("watchFault" in s.request for s in plan.steps):
        from contract import watch_cases
        if plan.profile != "replica" or plan not in watch_cases():
            raise ValueError("invalid watch fault")
        items = [(i, s) for i, s in enumerate(plan.steps) if "watchFault" in s.request]
        series = [i for i, s in enumerate(plan.steps) if "watchSeries" in s.request]
        if series:
            actions = items[0][1].request["watchFault"]
            attempts = loss.Attempts([], ["getMore"] * len(actions), actions, watch=True)
            with loss.discard_first(port, "", attempts=attempts) as relay:
                observations = invoke(binary, relay.server_address[1], plan)
            watch_series([observations[i] for i in series], attempts.applied)
            return observations
        actions = [s.request["watchFault"] for _, s in items]
        attempts = loss.Attempts([], [s.command for _, s in items], actions, watch=True)
        with loss.discard_first(port, "", attempts=attempts) as relay:
            observations = invoke(binary, relay.server_address[1], plan)
        for number, (index, call) in enumerate(items):
            result = observations[index]
            result["watchApplied"] = attempts.applied[number:number + 1]
            if "observeResume" in call.request:
                watch_batches(result)
        return observations
    if any("routerFault" in s.request for s in plan.steps):
        from contract import pinning_cases
        if plan.profile != replica.ROUTERS or plan not in pinning_cases():
            raise ValueError("invalid pinned transaction fault")
        connection_string(port, plan, None)
        (index, call), = ((i, s) for i, s in enumerate(plan.steps) if "routerFault" in s.request)
        attempts = loss.RouterFault(call.command, call.request["routerFault"])
        with loss.discard_first(port[0], "", attempts=attempts) as first, \
                loss.discard_first(port[1], "", attempts=attempts) as second:
            observations = invoke(binary, (first.server_address[1], second.server_address[1]), plan)
        observations[index]["routerApplied"] = attempts.applied
        return observations
    if any("overloadFaults" in s.request for s in plan.steps):
        from contract import overload_cases, overload_transactions
        source = overload_transactions if plan.name.startswith("driver-txn_overload_") else overload_cases
        if plan not in source():
            raise ValueError("invalid overload retry schedule")
        index, attempts = attempt_position(plan, "overloadFaults")
        with loss.discard_first(port, "", attempts=attempts) as relay:
            observations = invoke(binary, relay.server_address[1], plan)
        observations[index]["overloadApplied"] = attempts.applied
        return observations
    if any("writeFaults" in s.request for s in plan.steps):
        from contract import published_retry_cases
        if plan not in published_retry_cases():
            raise ValueError("invalid retryable write schedule")
        index, attempts = attempt_position(plan)
        with loss.discard_first(port, "", attempts=attempts) as relay:
            observations = invoke(binary, relay.server_address[1], plan)
        observations[index]["writeFaultsApplied"] = attempts.applied
        observations[index]["lostWriteReplies"] = attempts.replies
        return observations
    if type(plan) is handshake_env.Program:
        from contract import registered_environment
        if not registered_environment(plan):
            raise ValueError("unexpected C handshake environment")
        with client_frames.observe(port, environment=True) as relay:
            observations = invoke(binary, relay.server_address[1], plan)
        observations[0]["initialHandshake"] = relay.handshakes
        return observations
    from mongo80 import message_inputs, message_sections
    sections = any({message_sections.RULE, message_sections.SIZES, message_inputs.PRESERVE}.intersection(s.rules)
                   for s in plan.steps)
    if sections or any("client.codec_data" in s.rules for s in plan.steps):
        from contract import registered_compression
        if not registered_compression(plan, "client"):
            raise ValueError("unexpected C compression schedule")
        with client_frames.observe(port, sections=sections) as relay:
            observations = invoke(binary, relay.server_address[1], plan)
        observations[-1]["transport"] = {"handshakes": relay.handshakes, "requests": relay.requests}
        return observations
    if any("injectConcern" in s.request for s in plan.steps):
        from contract import concern_error_cases
        if plan not in concern_error_cases():
            raise ValueError("invalid write concern error schedule")
        index, call, skip = concern_position(plan)
        with loss.discard_first(port, call.command, concern=call.request["injectConcern"], skip=skip) as relay:
            observations = invoke(binary, relay.server_address[1], plan)
        if relay.discarded is not None:
            observations[index]["beforeConcern"] = relay.discarded
        return observations
    for key, family in (("findFaults", "GridFS"), ("readFaults", "runner read")):
        if not any(key in s.request for s in plan.steps):
            continue
        from contract import runner_reads
        allowed = grid_retries.histories if key == "findFaults" else runner_reads
        if plan not in allowed():
            raise ValueError(f"invalid {family} fault schedule")
        (index, call), = ((i, s) for i, s in enumerate(plan.steps) if key in s.request)
        with loss.discard_first(port, call.command, before=True, find_faults=call.request[key]) as relay:
            observations = invoke(binary, relay.server_address[1], plan)
        observations[index][key + "Applied"] = relay.applied
        return observations
    if any("closeRequest" in s.request for s in plan.steps):
        if plan not in transaction_faults.histories():
            raise ValueError("invalid transaction connection loss")
        (index, name), = ((i, s.request["closeRequest"]) for i, s in enumerate(plan.steps)
                          if "closeRequest" in s.request)
        with loss.discard_first(port, name, before=True) as relay:
            observations = invoke(binary, relay.server_address[1], plan)
        if relay.closed_request is not None:
            observations[index]["closedRequest"] = relay.closed_request
        return observations
    drops = [(i, s.request["dropReply"]) for i, s in enumerate(plan.steps) if "dropReply" in s.request]
    if not drops:
        return invoke(binary, port, plan)
    [(index, name)] = drops
    with loss.discard_first(port, name) as relay:
        observations = invoke(binary, relay.server_address[1], plan)
    if relay.discarded is not None:
        observations[index]["interruptedReply"] = relay.discarded
    return observations


def certificate_options(plan):
    if (plan.profile == replica.X509 or type(plan) is certificate_users.Settings or
            any(s.request.get("api") in ("mongoc_client_set_ssl_opts", "mongoc_client_pool_set_ssl_opts")
                or s.request.get("authMechanism") == certificate_users.MECHANISM for s in plan.steps)):
        import contract
        contract.check_certificate_client(plan)
    return type(plan) is certificate_users.Settings


def transaction_error_index(plan):
    """Only the reviewed interrupted statements may feed adjacent label lookups."""
    import contract_export
    if any("retainTransactionError" in s.request for s in plan.steps):
        raise ValueError("transaction error retention is adapter-only")
    first = next((i for i, s in enumerate(plan.steps) if s.request.get("api") == transaction_faults.HAS_LABEL), None)
    if first is None:
        return None
    plans = ((server_retries.transaction(command) for command in transaction_faults.CASES)
             if type(plan) is server_faults.Native else transaction_faults.histories())
    allowed = next((p for p in plans if p.name == plan.name), None)
    if (plan != allowed or contract_export.canonical(contract_export.term(plan)) !=
            contract_export.canonical(contract_export.term(allowed))):
        raise ValueError("unexpected transaction error-label call")
    return first - 1


def inputs(plan):
    """Resolve accounts made by this plan only. Never put credentials in argv."""
    database_api.authorized(plan)
    if session_retire.applies(plan) and not session_retire.registered(plan):
        raise ValueError("unregistered session retirement")
    client_errors.selected(plan, allow_peer=True)
    certificate_options(plan)
    retain = transaction_error_index(plan)
    passwords = {}
    for i, step in enumerate(plan.steps):
        request = bsoncodec.prepare_request(step.request)
        if i == retain:
            request = {**request, "retainTransactionError": step.command}
        if plan.profile in replica.TLS:
            if plan.profile == replica.X509 and {"client.x509_seed", "client.x509_open"}.intersection(step.rules):
                # The registered external account has no password to generate or remember.
                pass
            elif step.command == "createUser":
                cmd = request["command"]
                if type(step.request["command"].get("pwd")) is not FreshPassword:
                    raise ValueError("account must use a runtime input")
                passwords[request["database"], cmd["createUser"]] = cmd["pwd"]
            elif request["api"] == "mongoc_client_new_from_uri_with_error":
                key = request["authSource"], request["username"]
                if key not in passwords:
                    raise ValueError("unregistered test account")
                request = {**request, "password": passwords[key]}
        yield bsoncodec.encode(request)


def command_timeout(plan):
    # The generated-key boundary programs include 100,000 durable inserts
    # and a full readback. Their obligations specify no latency threshold.
    # Keep this watchdog separate from all user-specified timeout tests.
    if any("client.bulk_count" in s.rules for s in plan.steps):
        return 300
    if any("client.bulk_duplicates" in s.rules or "client.fault_bulk_duplicates" in s.rules for s in plan.steps):
        return 120  # Up to 100001 individually decoded duplicate key errors.
    if type(plan) is cursor_outage_client.Iteration:
        return 120
    if type(plan) is primary_change.Election:
        return 60
    from mongo80 import recipient_option_pairs
    return 600 if any(recipient_option_pairs.CLIENT in s.rules and s.command in recipient_option_pairs.SCOPE
                      or "client.unshard" in s.rules and s.command == "unshardCollection"
                      or "client.transfer" in s.rules and s.command == "moveCollection"
                      for s in plan.steps) else 10


def connection_string(port, plan, trust):
    import contract
    from mongo80 import member_scan
    if member_scan.selected(plan):
        return member_scan.uri(port, plan, trust)
    if any("ocspFixture" in s.request for s in plan.steps):
        import ocsp_target
        return ocsp_target.uri(port, plan, trust)
    if any("observeCatalogMember" in s.request for s in plan.steps):
        import enumeration_target
        return enumeration_target.uri(port, plan, trust)
    if any("observeSecondarySeed" in s.request for s in plan.steps):
        import secondary_target
        return secondary_target.uri(port, plan, trust)
    if any("genericProbe" in s.request for s in plan.steps):
        from mongo80 import generic_commands
        from mongo80.terms import same_pattern
        if (type(port) is not int or not 0 < port < 65536 or trust is not None or
                not any(same_pattern(plan, p) for p in generic_commands.commands())):
            raise ValueError("generic command requires a reviewed private program")
        topology = f"replicaSet={replica.SET_NAME}" if plan.profile == server_faults.PROFILE else "directConnection=true"
        return (f"mongodb://127.0.0.1:{port}/?{topology}&retryWrites=true&retryReads=true"
                "&serverSelectionTimeoutMS=5000&socketTimeoutMS=10000")
    if plan.name.startswith(session_fork.PREFIX) or any(
            {"forkIdentity", "forkSession"}.intersection(s.request) for s in plan.steps):
        if type(port) is not int or not 0 < port < 65536 or trust is not None or not session_fork.registered(plan):
            raise ValueError("invalid forked session schedule")
    if oidc.applies(plan):
        raise ValueError("OIDC callback programs require their private protocol peer")
    if queryable.applies(plan):
        from mongo80.terms import same_pattern
        if (type(port) is not int or not 0 < port < 65536 or trust is not None or
                not any(same_pattern(plan, p) for p in contract.queryable_programs())):
            raise ValueError("only reviewed QE operations on the private replica")
        return (f"mongodb://127.0.0.1:{port}/?replicaSet={replica.SET_NAME}&retryWrites=false&retryReads=false"
                f"&serverSelectionTimeoutMS=5000&socketTimeoutMS={command_timeout(plan) * 1000}")
    if (plan.profile in replica.VAULT_PROFILES or isinstance(plan, key_vault.Program) or any(
            "vault" in s.request or s.request.get("api", "").startswith(key_vault.PREFIX) for s in plan.steps)):
        from mongo80.terms import same_pattern
        if (type(port) is not int or not 0 < port < 65536 or trust is not None or
                not any(same_pattern(p, plan) for p in contract.vault_programs())):
            raise ValueError("key vault requires a registered private replica program")
        return (f"mongodb://127.0.0.1:{port}/?replicaSet={replica.SET_NAME}&retryWrites=false&retryReads=false"
                f"&serverSelectionTimeoutMS=5000&socketTimeoutMS={command_timeout(plan) * 1000}")
    if plan.profile == replica.BALANCED and type(plan) is not ordinary_connection.Connection:
        from mongo80 import balanced_logs
        from mongo80.terms import same_pattern
        if (type(port) is not int or not 0 < port < 65536 or trust is not None or
                not any(same_pattern(p, plan) for p in balanced_logs.histories())):
            raise ValueError("load balanced monitoring requires one reviewed private listener")
        extra = "&heartbeatFrequencyMS=500" if type(plan) is selection_logs.Selection else ""
        return (f"mongodb://127.0.0.1:{port}/?loadBalanced=true&directConnection=false&retryReads=false"
                f"&retryWrites=false&serverSelectionTimeoutMS=5000&socketTimeoutMS={command_timeout(plan) * 1000}{extra}")
    if type(plan) is cursor_outage_client.Program:
        raise ValueError("the outage requires separate setup, flush and iteration clients")
    if type(plan) is cursor_outage_client.Iteration:
        contract.verify_cursor_outage(plan, iteration=True)
        if type(port) is not int or not 0 < port < 65536 or trust is not None:
            raise ValueError("one private router port required")
        return (f"mongodb://127.0.0.1:{port}/?directConnection=false&retryWrites=false&retryReads=false"
                f"&serverSelectionTimeoutMS=5000&socketTimeoutMS={command_timeout(plan) * 1000}")
    if any("awaitRoutedEvent" in s.request for s in plan.steps) and not stream_routed.registered(plan):
        raise ValueError("unregistered routed change stream")
    if any("drainRemaining" in s.request for s in plan.steps):
        raise ValueError("unregistered C cursor drain")
    if (plan.name.startswith(stream_members.PREFIX) or any(
            {"watchPreference", "observeWatchTarget"}.intersection(s.request)
            for s in plan.steps)) and not (stream_router_faults.selected(plan) or stream_members.registered(plan)):
        raise ValueError("unregistered watch server selection")
    contract.check_socket_timeouts(plan)
    contract.check_topology_snapshots(plan)
    if type(plan) is socket_timeouts.Program and (type(port) is not int or not 0 < port < 65536 or trust is not None):
        raise ValueError("socket timeout program requires one private port")
    settings = certificate_options(plan)
    if settings and (type(port) is not int or not 0 < port < 65536 or trust is None or Path(trust).name != "ca.pem"):
        raise ValueError("private certificate settings require one loopback port and test CA")
    if (plan.name.startswith(session_preference.PREFIX) or any(
            {"cursorPreference", "observeCursorTarget", "observeCursorService"}.intersection(s.request)
            for s in plan.steps)):
        if not session_preference.registered(plan):
            raise ValueError("unregistered session read preference")
        if session_preference.routed(plan):
            if type(port) is not int or not 0 < port < 65536 or trust is not None:
                raise ValueError("expected one owned session router")
            option = "loadBalanced=true" if session_preference.balanced(plan) else "directConnection=false"
            return (f"mongodb://127.0.0.1:{port}/?{option}&retryReads=false&retryWrites=false"
                    "&serverSelectionTimeoutMS=5000&socketTimeoutMS=15000")
    if plan.name.startswith(session_reuse.PREFIX) or any("poolOrder" in s.request for s in plan.steps):
        contract.check_session_order(plan)
    if type(plan) is pool_settings.PoolHistory or any(
            {"poolSlot", "sessionTrials"}.intersection(s.request) for s in plan.steps):
        contract.check_pool_settings(plan)
        if type(port) is not int or not 0 < port < 65536 or trust is not None:
            raise ValueError("client pool requires one private port")
    controls = {"failPointControl", "defaultClient", "observeServerReplies", "poolOptions", "controlFixture"}
    controls.update(("routerController", "observeAttemptPorts", "afterAttempt", "observeAttemptMembers"))
    if any({"client.validation_info", "client.collection_validation"}.intersection(s.rules) for s in plan.steps):
        from mongo80 import insert_details
        if (type(port) is not int or not 0 < port < 65536 or trust is not None
                or not insert_details.registered(plan)):
            raise ValueError("unregistered insert validation observation")
        controls.remove("observeServerReplies")
    if session_retire.applies(plan):
        if (type(port) is not int or not 0 < port < 65536 or trust is not None
                or not session_retire.registered(plan)):
            raise ValueError("unregistered session retirement observation")
        controls.remove("observeServerReplies")
    if any("client.setter_find" in s.rules for s in plan.steps):
        from mongo80 import setter_mapping
        if (type(port) is not int or not 0 < port < 65536 or trust is not None
                or not setter_mapping.registered(plan)):
            raise ValueError("unregistered cursor setter observation")
        controls.remove("observeServerReplies")
    if any("client.bulk_pages" in s.rules for s in plan.steps):
        from mongo80 import bulk_pages
        if (type(port) is not int or not 0 < port < 65536 or trust is not None
                or not bulk_pages.registered(plan)):
            raise ValueError("unregistered bulk cursor observation")
        controls.remove("observeServerReplies")
    if any("sessionJitter" in s.request for s in plan.steps):
        from mongo80 import transaction_backoff
        from mongo80.terms import same_pattern
        if not transaction_backoff.selected(plan) or not same_pattern(plan, transaction_backoff.pair()):
            raise ValueError("unreviewed transaction timing program")
    if any("shortTransactionLimit" in s.request for s in plan.steps):
        from mongo80 import transaction_timeout
        from mongo80.terms import same_pattern
        if not transaction_timeout.selected(plan) or not any(
                same_pattern(plan, expected) for expected in transaction_timeout.histories()):
            raise ValueError("unreviewed transaction timeout program")
    if (type(plan) is server_faults.Native or plan.profile in (server_faults.PROFILE, server_routers.PROFILE) or
            any(controls.intersection(s.request)
                or s.command == "configureFailPoint" for s in plan.steps)):
        import contract_export
        suite = server_routers.SUITE if plan.profile == server_routers.PROFILE else server_faults.SUITE
        if server_discovery.matches(plan):
            suite = server_discovery.SUITE
        allowed = next((p for p in contract.compile_plans(suite) if p.name == plan.name), None)
        if (type(plan) is not server_faults.Native or plan != allowed or trust is not None or
                contract_export.canonical(contract_export.term(plan)) !=
                contract_export.canonical(contract_export.term(allowed))):
            raise ValueError("unreviewed server fault program")
        if suite == server_discovery.SUITE:
            if plan.profile == server_routers.PROFILE:
                if type(port) is not tuple or len(port) != 2 or port[0] == port[1]:
                    raise ValueError("discovery needs an isolated router endpoint")
                port = port[0]
            if type(port) is not int or not 0 < port < 65536:
                raise ValueError("discovery needs a private port")
            options, = (s.request["poolOptions"] for s in plan.steps if "poolOptions" in s.request)
            options = {"retryWrites": plan.retry_writes, "retryReads": plan.retry_reads, **options}
            encoded = "&".join(k + "=" + (str(v).lower() if type(v) is bool else quote(str(v), safe=""))
                               for k, v in options.items())
            return f"mongodb://127.0.0.1:{port}/?{encoded}"
    if any({"pairedCall", "queuedCalls"}.intersection(s.request) for s in plan.steps):
        if type(plan) is not monitor_recovery.Recovery or plan not in monitor_recovery.histories():
            raise ValueError("unreviewed pool borrowers")
    election = type(plan) is primary_change.Election
    if election or any({"electionControl", "recordPrimary", "observeElection"}.intersection(s.request)
                       for s in plan.steps):
        if not election or plan not in primary_change.histories():
            raise ValueError("primary change requires a reviewed private election")
    retry = "true" if plan.retry_writes else "false"
    reads = "true" if plan.retry_reads else "false"
    direct = "false" if plan.profile in (*server_routers.ROUTED, replica.VOTERS) else "true"
    if type(plan) is topology_events.Lifecycle:
        if plan.direct is not False or plan not in (*topology_events.histories(), *topology_snapshots.histories()):
            raise ValueError("invalid topology lifecycle")
        if plan.profile == "standalone" and (type(port) is not int or not 0 < port < 65536):
            raise ValueError("one private standalone port required")
        direct = "false"
    if type(plan) is topology_logs.Journal:
        admitted = (topology_logs.histories() if plan.application is None
                    else [case.compile()[0] for case in heartbeat_outage.CASES])
        if plan.direct is not False or plan not in admitted:
            raise ValueError("invalid topology log profile")
        direct = "false"
    balance = ""
    if type(plan) is ordinary_connection.Connection:
        from mongo80 import balanced
        if type(plan.load_balanced) is not bool or plan not in (*ordinary_connection.histories(), balanced.client()):
            raise ValueError("invalid load balancing URI")
        if plan.load_balanced:
            direct = "false"
        balance = "&loadBalanced=" + str(plan.load_balanced).lower()
    wait = command_timeout(plan)
    if plan.profile == replica.VOTERS:
        if (type(port) is not tuple or len(port) != 3 or len(set(port)) != 3
                or any(type(p) is not int or not 0 < p < 65536 for p in port)):
            raise ValueError("three distinct private voter ports required")
        seeds = ",".join(f"localhost:{p}" for p in port)
    elif plan.profile in server_routers.PAIRS:
        if (type(port) is not tuple or len(port) != 2 or port[0] == port[1]
                or any(type(p) is not int or not 0 < p < 65536 for p in port)):
            raise ValueError("two distinct private router ports required")
        # Some private schedules require exactly one known router.
        single = stream_router_faults.selected(plan) or router_retries.one_seed(plan)
        endpoints = port[:1] if single else port
        seeds = ",".join(f"127.0.0.1:{p}" for p in endpoints)
    else:
        seeds = f"127.0.0.1:{port}"
    pooled = type(plan) is selection_logs.Selection
    timeout = plan.selection_timeout_ms if pooled else plan.selection_ms if election else 5000
    socket_ms = (plan.socket_ms if type(plan) is monitor_recovery.Recovery and plan.socket_ms else wait * 1000)
    uri = f"mongodb://{seeds}/?directConnection={direct}&retryWrites={retry}&retryReads={reads}"
    if plan.name.startswith(handshake_mechanisms.PREFIX):
        database, source = handshake_mechanisms.settings(plan)
        uri = uri.replace("/?", "/" + database + "?", 1)
        if source is not None:
            uri += "&authSource=" + quote(source, safe="")
    if distinct_priming.selected(plan):
        if not distinct_priming.registered(plan):
            raise ValueError("unregistered distinct priming")
    elif plan.name.startswith(transaction_selection.PREFIX) or any(
            {"sampleRouters", "observeTxnHost"}.intersection(s.request) for s in plan.steps):
        if not transaction_selection.registered(plan):
            raise ValueError("unregistered transaction selection")
        uri += "&localThresholdMS=1000"
    if type(plan) is not server_faults.Native:
        uri += f"&serverSelectionTimeoutMS={timeout}&socketTimeoutMS={socket_ms}{balance}"
    if pooled:
        application = None if plan.profile == replica.VOTERS else selection_logs.APPLICATION
        if (plan.profile not in selection_logs.PROFILES.values() or plan.application != application
                or plan.retry_reads or plan.retry_writes or timeout != 2000 or plan.heartbeat_ms != 500):
            raise ValueError("invalid pooled selection profile")
        uri += f"&heartbeatFrequencyMS={plan.heartbeat_ms}"
        if application:
            uri += "&appName=" + quote(application, safe="")
    if type(plan) is heartbeat_modes.Monitor:
        if plan not in heartbeat_modes.histories():
            raise ValueError("invalid monitoring mode profile")
        if plan.mode is not None:
            uri += "&serverMonitoringMode=" + plan.mode
        if plan.heartbeat_ms is not None:
            uri += f"&heartbeatFrequencyMS={plan.heartbeat_ms}"
    if type(plan) is topology_logs.Journal and plan.application:
        uri += "&appName=" + quote(plan.application, safe="")
    if type(plan) is monitor_recovery.Recovery:
        if plan not in monitor_recovery.histories():
            raise ValueError("invalid monitor recovery options")
        if plan.checkout:
            uri += "&serverMonitoringMode=poll"
        if plan.queued:
            uri += "&maxPoolSize=1"
        uri += (f"&connectTimeoutMS={plan.connect_ms}&heartbeatFrequencyMS={plan.heartbeat_ms}"
                "&appName=" + quote(plan.application, safe=""))
    if adaptive_retries.selected(plan):
        uri += adaptive_retries.options(plan)
    if plan.profile == replica.VOTERS:
        uri += f"&replicaSet={replica.SET_NAME}"
        if retry_members.selected(plan):
            uri += retry_members.options(plan)
    if election:
        uri += f"&w=majority&appName={plan.application}&heartbeatFrequencyMS={plan.heartbeat_ms}"
    if type(plan) is monitored_batches.ClientDefault:
        if (type(plan.uri_w) is not int or plan.uri_w != 0 or plan.profile != "standalone"
                or plan.retry_reads or plan.retry_writes):
            raise ValueError("invalid unacknowledged monitor profile")
        uri += "&w=0"
    if type(plan) is server_faults.Native and plan.suite == private_logs.SUITE:
        uri += "&appName=" + quote(private_logs.APPLICATION, safe="")
    if type(plan) is private_logs.LogClient:
        if plan.application != private_logs.APPLICATION or plan.profile != "standalone":
            raise ValueError("invalid private logger")
        uri += "&appName=" + quote(plan.application, safe="")
    if type(plan) is transaction_writes.WriteHistory and plan.majority:
        if plan.profile != "replica":
            raise ValueError("invalid transaction client profile")
        uri += "&w=majority"
    if type(plan) is runner_callbacks.Program:
        if plan not in runner_callbacks.histories():
            raise ValueError("invalid transaction callback options")
        if plan.client_defaults:
            uri += "&readConcernLevel=local&w=1"
    if isinstance(plan, preferred_output.Preferred):
        if (plan.read_level, plan.write) != ("local", 1) or plan.profile not in ("replica", replica.STORE):
            raise ValueError("invalid aggregate concern profile")
        uri += f"&readConcernLevel={plan.read_level}&w={plan.write}"
    from mongo80 import api_uri
    if api_uri.selected(plan):
        extra = api_uri.option_text(plan)
        if extra:
            uri += "&" + extra
    if any("compressorOffer" in s.request for s in plan.steps):
        from mongo80 import compression_ping
        if (plan.profile not in compression_ping.ENABLED or trust is not None
                or not contract.registered_compression(plan, "client")):
            raise ValueError("unregistered ping compressor offer")
        uri += "&compressors=" + plan.steps[0].request["compressorOffer"]
    if type(plan) is descriptions.View and plan.codec:
        if plan not in descriptions.clients():
            raise ValueError("invalid endpoint description")
        uri += "&compressors=" + plan.codec
    if (plan.profile in replica.TLS) != (trust is not None):
        raise ValueError("TLS configuration does not match the requested profile")
    if settings:
        other = Path(trust).resolve().parent / "other" / "ca.pem"
        uri += "&tls=true&tlsCAFile=" + quote(str(other), safe="")
    elif trust is not None:
        uri += "&tls=true&tlsCAFile=" + quote(str(trust), safe="")
        if plan.profile == replica.X509 and plan.name not in certificate_users.REGISTRATIONS.values():
            uri += "&tlsCertificateKeyFile=" + quote(str(Path(trust).with_name("client.pem")), safe="")
    return uri


def catalog_batches(iterations):
    """Record the last cursor reply even when invalidate was buffered."""
    all_batches = []
    for result in iterations:
        batches = result.pop("batches")
        if len(batches) != len(result["continuations"]):
            raise ValueError("unmatched catalog watch continuation")
        all_batches.extend(batches)
    if all_batches:
        iterations[-1].update(previousBatches=all_batches[:-1], terminalBatch=all_batches[-1],
                              received=sum(batch["count"] for batch in all_batches))


def project_topology(step, observed):
    """Apply just the published debug ignore list and explicit prefix limit."""
    if "heartbeatEvents" in observed:
        key = "mongoc_apm_server_heartbeat_" + step.request["waitFor"] + "_get_awaited"
        observed["matchedBeats"] = [item[key] for item in observed.pop("heartbeatEvents") if key in item]
    if "ignoreMessages" in step.request:
        ignored = step.request["ignoreMessages"]
        rows = []
        for row in observed["logs"]:
            calls = row["calls"]
            if (calls[topology_logs.log.LEVEL] == "Debug" and calls[topology_logs.log.COMPONENT] == "topology"
                    and calls[topology_logs.GET_MESSAGE] in ignored):
                continue
            rows.append(row)
        observed["logs"] = rows[:step.request.get("prefixMessages")]


def after_rtt(args, env, calls, rtt, timeout, *, prefix=4):
    """Send only setup and pool checkout until the separate RTT monitor has polled."""
    with subprocess.Popen(args, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
        try:
            child.stdin.write(b"".join(calls[:prefix]))
            child.stdin.flush()
            if not rtt.wait(5):
                raise Violation("C round-trip monitor did not finish its initial poll")
            stdout, stderr = child.communicate(b"".join(calls[prefix:]), timeout=timeout)
        finally:
            if child.poll() is None:
                child.kill()
                child.communicate()
    return subprocess.CompletedProcess(args, child.returncode, stdout, stderr)


def cursor_reply(channel, index):
    import wire
    try:
        size = wire.read_exact(channel, 4)
        length = int.from_bytes(size, "little", signed=True)
        if not 5 <= length <= 16 * 1024 * 1024:
            raise ValueError("invalid C cursor output size")
        body = wire.read_exact(channel, length - 4)
    except (ValueError, Violation, OSError) as error:
        raise MalformedReply(index, error) from error
    try:
        return bsoncodec.decode(size + body)
    except (ValueError, Violation) as error:
        raise MalformedReply(index, error, complete=True) from error


def live_cursor(binary, port, plan):
    """Submit one C call at a time. The caller verifies each reply before sending the next."""
    if not cursor_outage_client.between_calls(plan):
        raise ValueError("a registered interruption between C calls is required")
    uri = connection_string(port, plan, None)
    requests = list(inputs(plan))
    return _live_calls(binary, uri, plan, requests.__getitem__)


def compaction_action(step, issue, attempts):
    """Repeat only a fully observed busy transition in the registered application."""
    from mongo80.terms import check
    observed = issue()
    if type(step) is not maintenance.Transition:
        return observed
    for repeats in range(step.retries + 1):
        attempts["calls"] = repeats + 1
        try:
            check(step.busy, observed, {}, "busy")
        except Violation:
            if repeats < step.injected:
                # A success before all scheduled refusals is itself a failure.
                raise
            # The caller still has to check the complete success predicate.
            return observed
        if repeats == step.retries:
            return observed
        time.sleep(step.pause_ms / 1000)
        observed = issue()


def live_compaction(binary, port, plan, attempts):
    from mongo80.terms import same_pattern
    if not any(same_pattern(plan, p) for p in (maintenance.retrying(), *maintenance.controlled())):
        raise ValueError("a registered background compaction application is required")
    uri = connection_string(port, plan, None)
    requests = list(inputs(plan))
    return _live_calls(binary, uri, plan, requests.__getitem__,
                       action=lambda step, issue: compaction_action(step, issue, attempts))


def live_search_constraint(binary, port, plan, bindings):
    """Run each API call inside its own search service expectations."""
    from mongo80 import operator_trials, search_constraints, search_option_pairs, stable_client
    from mongo80.terms import same_pattern
    if plan.name.startswith("driver-" + search_option_pairs.PREFIX):
        pairs = search_option_pairs.histories(driver=True)
    else:
        pairs = (operator_trials.monitored(p) for p in search_constraints.cases(driver=True))
    if not any(same_pattern(plan, p) for p in stable_client.ordinary(pairs)):
        raise ValueError("a registered search constraint is required")
    return _bound_calls(binary, port, plan, bindings)


BOUND_CURSORS = ("driver-capped_type_getMore_", "driver-capped_type_killCursors_", "driver-cursor_collection_",
                 "driver-api_cursor_field_", "driver-api_more_control_",
                 "driver-api_stable_cursor_one", "driver-api_stable_cursor_mixed", "driver-api_stable_stream_")


ADMIN_CONFIGS = ("driver-admin_type_config", "driver-admin_type_config_force",
                 "driver-topology_force_term", "driver-topology_force_omitted")
PRIMARY_CONTROL = "driver-topology_repeat_primary_client"


IDENTITY_PREFIX = "driver-typed_identity_"
SESSION_PREFIX = ("driver-typed_session_", "driver-api_stable_session_", *session_methods.prefixes())


def live_session_selector(binary, port, plan, bindings):
    """Use only the registered selector with the result of its own startSession."""
    if plan.name.startswith(session_methods.prefixes()):
        if type(port) is not int or not 0 < port < 65536 or not session_methods.approved(plan):
            raise ValueError("invalid session method schedule")
        return _bound_calls(binary, port, plan, bindings)
    from mongo80 import api_stable_session, declared_sessions, stable_client
    from mongo80.terms import same_pattern
    if plan.name.startswith("driver-" + api_stable_session.PREFIX):
        expected = api_stable_session.histories(driver=True)
    else:
        expected = stable_client.ordinary(declared_sessions.histories(driver=True))
    if not plan.name.startswith(SESSION_PREFIX) or not any(same_pattern(plan, p) for p in expected):
        raise ValueError("expected a registered session selector")
    return _bound_calls(binary, port, plan, bindings)


def live_identity(binary, port, plan, bindings):
    """Resolve the catalog UUID on the same client after checking its listing."""
    from mongo80 import declared_identity, stable_client
    from mongo80.terms import same_pattern
    expected = stable_client.ordinary(declared_identity.histories(driver=True))
    if not plan.name.startswith(IDENTITY_PREFIX) or not any(same_pattern(plan, p) for p in expected):
        raise ValueError("expected a registered collection identity history")
    return _bound_calls(binary, port, plan, bindings)


def live_primary_control(binary, port, plan, bindings):
    """Resolve only the private deployment address in the registered repeat-init control."""
    from mongo80 import monitored_replica
    from mongo80.terms import same_pattern
    if not same_pattern(plan, monitored_replica.history(driver=True)):
        raise ValueError("expected the initialized primary control")
    return _bound_calls(binary, port, plan, bindings)


def live_admin_config(binary, port, plan, bindings):
    """Only the registered one-voter tag changes use a live config version."""
    from mongo80 import admin_option_pairs as admin, secondary_reconfiguration, stable_client
    from mongo80.terms import same_pattern
    expected = (*stable_client.ordinary([admin.history(f, driver=True) for f in (admin.config, admin.config_force)]),
                *secondary_reconfiguration.histories(driver=True))
    if not any(same_pattern(plan, p) for p in expected):
        raise ValueError("expected the single-voter configuration control")
    return _bound_calls(binary, port, plan, bindings)


def live_cursor_command(binary, port, plan, bindings):
    """Use the live ID from the first batch, on the same client as the opening call."""
    from mongo80 import api_cursor_controls, api_cursor_fields, capped_option_pairs, cursor_collection, stable_client
    from mongo80.terms import same_pattern
    if plan.name.startswith("driver-" + api_cursor_fields.PREFIX):
        candidates = api_cursor_fields.histories(driver=True)
    elif plan.name.startswith("driver-" + api_cursor_controls.PREFIX):
        candidates = api_cursor_controls.histories(driver=True)
    elif plan.name.startswith("driver-api_stable_cursor_"):
        from mongo80 import api_stable_cursor
        candidates = (api_stable_cursor.close(mixed, driver=True) for mixed in (False, True))
    elif plan.name.startswith("driver-api_stable_stream_"):
        from mongo80 import api_stable_stream
        candidates = api_stable_stream.histories(driver=True)
    else:
        module = cursor_collection if plan.name.startswith("driver-" + cursor_collection.PREFIX) else capped_option_pairs
        candidates = stable_client.ordinary(module.histories(driver=True))
    if not plan.name.startswith(BOUND_CURSORS) or not any(same_pattern(plan, p) for p in candidates):
        raise ValueError("a registered cursor command history is required")
    return _bound_calls(binary, port, plan, bindings)


WATCH_POSITIONS = (stream_initial.PREFIX, stream_expired.PREFIX, stream_members.PREFIX, stream_routed.PREFIX)


def live_watch_constraint(binary, port, plan, bindings):
    """Delay each C call until the preceding reply has passed and bound its handles."""
    from mongo80 import operator_trials, stable_client, stream_constraints
    from mongo80.terms import same_pattern
    if plan.name.startswith(stream_routed.PREFIX):
        if not stream_routed.registered(plan):
            raise ValueError("unregistered routed change stream")
        return _bound_calls(binary, port, plan, bindings)
    if plan.name.startswith(stream_members.PREFIX):
        if not stream_members.registered(plan):
            raise ValueError("unregistered watch server selection")
        return _bound_calls(binary, port, plan, bindings)
    if plan.name.startswith(stream_expired.PREFIX):
        if not stream_expired.registered(plan):
            raise ValueError("unregistered interrupted change stream batch")
        return _bound_calls(binary, port, plan, bindings)
    if plan.name.startswith(stream_initial.PREFIX):
        if not stream_initial.registered(plan):
            raise ValueError("unregistered initial change stream batch")
        return _bound_calls(binary, port, plan, bindings)
    watches = (operator_trials.monitored(p) for p in stream_constraints.cases(driver=True))
    if not any(same_pattern(plan, p) for p in stable_client.ordinary(watches)):
        raise ValueError("a registered change stream constraint is required")
    return _bound_calls(binary, port, plan, bindings)


def live_encryption(binary, port, plan, bindings):
    """Resolve only values already bound by a successful call in this history."""
    if type(plan) not in (queryable.Program, key_vault.Program):
        raise ValueError("a registered encryption program is required")
    return _bound_calls(binary, port, plan, bindings)


def live_isolation(binary, ports, plan):
    from mongo80.terms import same_pattern
    if not any(same_pattern(plan, expected) for expected in isolation_client.histories()):
        raise ValueError("unrecognized client replication schedule")
    uri = connection_string(ports, plan, None)
    return _live_calls(binary, uri, plan, lambda index: bsoncodec.encode(plan.steps[index].request))


def _bound_calls(binary, port, plan, bindings):
    from mongo80.terms import resolve
    uri = connection_string(port, plan, None)

    def request(index):
        doc = resolve(plan.steps[index].request, bindings)
        if type(plan) is key_vault.Program and "invalidLocalFixture" in doc:
            from mongo80 import decrypt_events
            doc = decrypt_events.invalid_fixture(doc)
        return bsoncodec.encode(doc)

    return _live_calls(binary, uri, plan, request)


@contextmanager
def _live_calls(binary, uri, plan, request, *, action=None, heartbeat_pool=False, selection_wait=None):
    wait = command_timeout(plan) + 25
    args = [binary, uri]
    if selection_wait is not None:
        from mongo80 import monitor_progress
        if heartbeat_pool or not monitor_progress.registered(plan):
            raise ValueError("expected a monitor progress program")
        args.append("--pool")
    elif heartbeat_pool:
        from mongo80 import background_auth, session_heartbeat
        if not background_auth.pooled(plan) and not session_heartbeat.pooled(plan):
            raise ValueError("expected a pooled heartbeat clock program")
        args.append("--pool")
    channel, peer = socket.socketpair()
    with channel, peer, tempfile.TemporaryFile() as errors, subprocess.Popen(
            args, env=adapter_env(binary), stdin=peer, stdout=peer, stderr=errors) as child:
        peer.close()
        channel.settimeout(wait)
        sent = 0

        def advance():
            nonlocal sent
            if sent == len(plan.steps):
                raise ValueError("unexpected extra C cursor call")
            step = plan.steps[sent]
            encoded = request(sent)
            sent += 1

            def issue():
                channel.sendall(encoded)
                if selection_wait is not None and step.command:
                    if cursor_reply(channel, sent) != {"selectionWaiting": True}:
                        raise ValueError("no selection wait before discovery")
                    selection_wait.set()
                result = cursor_reply(channel, sent)
                return project_observations(plan, [step], [result])[0]

            return issue() if action is None else action(step, issue)

        try:
            yield advance
            if sent != len(plan.steps):
                raise ValueError("unfinished C cursor application")
            channel.shutdown(socket.SHUT_WR)
            if channel.recv(1):
                raise ValueError("unexpected extra C cursor output")
            if child.wait(timeout=wait):
                if type(plan) is queryable.Program:
                    raise ValueError(f"QE adapter exited {child.returncode}")
                errors.seek(0)
                detail = errors.read(800).decode(errors="replace")
                raise ValueError(f"C cursor application exited {child.returncode} {detail}")
        except subprocess.TimeoutExpired as error:
            raise ValueError("C cursor application did not terminate") from error
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()


def refresh_cache(call, issue):
    """Reissue only the same read and only on the complete preceding result."""
    if call.previous is None:
        return issue()
    from mongo80.terms import check
    deadline = time.monotonic() + call.window
    while True:
        value = issue()
        left = deadline - time.monotonic()
        if left < 0:
            raise Violation("observation window elapsed")
        try:
            check(call.previous, value, {}, "previous observation")
        except Violation:
            # The ordinary application checker must accept this result.
            return value
        if not left:
            raise Violation("observation window elapsed")
        time.sleep(min(0.1, left))


@contextmanager
def live_interruption(binary, port, plan):
    """Use private connections and never take the operation ID from a caller."""
    from mongo80.terms import check, resolve, same_pattern
    if not same_pattern(plan, monitored_interrupt.history()):
        raise ValueError("expected the private C interruption schedule")
    writer, = (s for s in plan.steps if type(s) is monitored_interrupt.Writer)
    worker = replace(plan, steps=(writer,))
    control = replace(plan, steps=tuple(s for s in plan.steps if s is not writer))
    uri = connection_string(port, plan, None)
    owned = {}

    def request(index):
        return bsoncodec.encode(resolve(control.steps[index].request, owned))

    def action(step, issue):
        return refresh_cache(step, issue) if type(step) is monitored_interrupt.Observe else issue()

    # Close both child processes before joining the worker, including
    # when identification fails while the write is still blocked.
    with ThreadPoolExecutor(max_workers=1) as pool, _bound_calls(binary, port, worker, {}) as write, \
            _live_calls(binary, uri, control, request, action=action) as observe:
        order = iter(plan.steps)
        pending = None

        def advance():
            nonlocal pending
            step = next(order)
            if type(step) is monitored_interrupt.Observe:
                pending = pool.submit(write)
            result = pending.result() if step is writer else observe()
            # Check before advancing even when called outside the report runner.
            check(step.expect, result, owned, "private C schedule")
            return result

        yield advance


@contextmanager
def live_router_cache(binary, ports, plan, trust):
    """Keep independent clients on each router. Resolve fresh inputs just once."""
    from contextlib import ExitStack
    if (not router_cache.registered(plan) or type(ports) is not tuple or len(ports) != 2
            or any(type(p) is not int or not 0 < p < 65536 for p in ports) or ports[0] == ports[1]
            or trust is None or Path(trust).name != "ca.pem"):
        raise ValueError("two private authenticated routers required")
    batch = list(inputs(plan))
    with ExitStack() as stack:
        clients = []
        for index, port in enumerate(ports):
            uri = connection_string(port, plan, trust)
            selected = [(s, data) for s, data in zip(plan.steps, batch, strict=True) if s.router == index]
            calls, requests = zip(*selected)
            local = replace(plan, steps=calls)
            client = _live_calls(binary, uri, local, requests.__getitem__, action=refresh_cache)
            clients.append(stack.enter_context(client))

        pending = iter(enumerate(plan.steps, 1))

        def advance():
            position, step = next(pending)
            try:
                return clients[step.router]()
            except MalformedReply as exc:
                raise MalformedReply(position, exc, complete=exc.complete) from exc

        yield advance


def handshake_settings(env, plan):
    from contract import registered_environment
    if not registered_environment(plan):
        raise ValueError("unexpected environment program")
    # The observer process receives only the runtime library path
    # and public fixture variables. Never forward ambient identities.
    return {**{k: env[k] for k in ("LD_LIBRARY_PATH", "PATH") if k in env}, **dict(plan.variables)}


def invoke(binary, port, plan, *, trust=None, rtt=None, removal_peer=None):
    if removal_peer is not None:
        import grid_indices
        grid_indices.private(removal_peer, port, plan)
    if router_cache.registered(plan):
        raise ValueError("router cache reads require two interactive C clients")
    if isinstance(plan, isolation_client.Program) or any(isinstance(s, isolation_client.Controlled) for s in plan.steps):
        raise ValueError("C session replication controls require interactive execution")
    if plan.name == maintenance.RETRY or any(type(s) is maintenance.Transition for s in plan.steps):
        raise ValueError("automatic compaction repetitions require call-by-call execution")
    if cursor_outage_client.between_calls(plan):
        raise ValueError("a live cursor requires call-by-call execution")
    uri = connection_string(port, plan, trust)
    if plan.steps[0].request.get("secondClient") and "ocspFixture" in plan.steps[0].request:
        from mongo80 import ocsp_paths
        plan = ocsp_paths.calls(plan)
    if type(plan) in (monitor_recovery.Recovery, primary_change.Election):
        # The first and last calls run on independent, unmodified clients.
        plan = replace(plan, steps=plan.steps[1:-1])
    steps = plan.steps
    wait = command_timeout(plan)
    batch = list(inputs(plan))
    try:
        args = [binary, uri]
        options = {}
        if type(plan) is certificate_users.Settings:
            args[0] = Path(binary).resolve()
            args.append("--x509-pool" if plan.pooled else "--x509-client")
            options["cwd"] = Path(trust).resolve().parent
        if server_discovery.matches(plan) or (type(plan) is socket_timeouts.Program and plan.pooled) or type(plan) in (
                selection_logs.Selection, topology_events.Lifecycle, heartbeat_modes.Monitor, pool_settings.PoolHistory,
                topology_logs.Journal, monitor_recovery.Recovery, primary_change.Election):
            args.append("--pool")
        elif client_errors.selected(plan, allow_peer=True):
            args.append("--error-api")
        env = adapter_env(binary)
        if type(plan) is log_output.Program or plan.name.startswith(log_output.PREFIX):
            import log_output_target
            values = log_output_target.capture(binary, uri, plan, env, batch, wait + 25)
            return project_observations(plan, steps, values)
        if type(plan) is handshake_env.Program:
            env = handshake_settings(env, plan)
        if server_discovery.matches(plan) or type(plan) in (
                heartbeat_modes.Monitor, monitor_recovery.Recovery, primary_change.Election):
            # Use only the selected fixture's provider signals.
            for key in {k for variables in heartbeat_modes.FAAS.values() for k in variables}:
                env.pop(key, None)
            if type(plan) is heartbeat_modes.Monitor and plan.environment:
                env.update(heartbeat_modes.FAAS[plan.environment])
        native_poll = server_discovery.matches(plan) and any(server_recovery.CHECKOUT in s.rules for s in steps)
        if native_poll or type(plan) is monitor_recovery.Recovery and plan.checkout:
            if rtt is None:
                raise ValueError("missing RTT observation gate")
            prefix = next(i for i, s in enumerate(steps) if s.request.get("failPointControl")) if native_poll else 4
            result = after_rtt(args, env, batch, rtt, wait + 25, prefix=prefix)
        else:
            result = subprocess.run(args, env=env, input=b"".join(batch),
                                    capture_output=True, timeout=wait + 25, **options)
    except subprocess.TimeoutExpired as error:
        raise ValueError(f"libmongoc adapter did not respond within {wait + 25} seconds") from error
    if result.returncode:
        if plan.profile in (*replica.VAULT_PROFILES, replica.QUERYABLE):
            raise ValueError(f"key vault adapter exited {result.returncode}")
        if trust or any(s.command in ("createUser", "updateUser", "usersInfo") for s in steps):
            raise ValueError(f"account adapter exited {result.returncode}")
        detail = result.stderr.decode(errors="replace")[-800:]
        raise ValueError(f"libmongoc adapter exited {result.returncode} {detail}")
    shard_maps = {i for i, step in enumerate(steps, 1)
                  if step.command == "getShardMap" and "client.router_addresses" in step.rules}
    if removal_peer is not None:
        observations = grid_indices.results(plan, result.stdout)
    else:
        corpus = any({"client.corpus_storage", "client.column_validation"}.intersection(s.rules) for s in steps)
        observations = decode_results(result.stdout, len(steps), shard_maps=shard_maps, corpus=corpus)
    return project_observations(plan, steps, observations)


def decode_results(data, count, *, shard_maps=(), corpus=False):
    stream = bsoncodec.Reader(data, corpus=corpus)
    observations = []
    for index in range(1, count + 1):
        try:
            observations.append(stream.document(driver_map=index in shard_maps))
        except (Violation, ValueError) as error:
            raise MalformedReply(index, error) from error
    if stream.pos != stream.end:
        raise ValueError("unexpected extra libmongoc output")
    return observations


def routed_batches(result):
    """Pair each clean empty batch with the cached token and the following command."""
    cached = result.pop("pendingTokens")
    n = len(cached)
    starts, batches = result["events"], result["batches"]
    if n > 63 or n >= len(starts) or n >= len(batches):
        raise ValueError("unmatched routed change stream observation")
    waiting = []
    for token, batch, command in zip(cached, batches[-n-1:-1], starts[len(starts)-n:], strict=True):
        post = batch.get("postBatchResumeToken")
        same = type(post) is dict and bsoncodec.encode(token) == bsoncodec.encode(post)
        waiting.append({"batch": batch, "cached": token, "sameToken": same, "continuation": command})
    result.update(events=starts[:len(starts)-n], batches=[*batches[:-n-1], batches[-1]],
                  pendingBatches=waiting)


def session_counts(rounds):
    """Compute distinct ids from the same started events the matcher sees."""
    from mongo80.terms import Kind
    result = []
    for trial in rounds:
        ids = set()
        for worker in trial:
            for event in worker["events"]:
                lsid = event["command"].get("lsid")
                # Missing and ill-typed ids must also fail the event predicate.
                if type(lsid) is dict and Kind.UUID4.accepts(lsid.get("id")):
                    ids.add(lsid["id"])
        result.append({"distinct": len(ids)})
    return result


def project_observations(plan, steps, observations):
    if plan.name.startswith(session_retire.PREFIX):
        session_retirement.summarize(observations)
    terminal = []
    for step, result in zip(steps, observations, strict=True):
        if "sessionTrials" in step.request:
            result["counts"] = session_counts(result["rounds"])
        if type(step) is monitored_interrupt.Writer:
            result["outcome"] = {k: result.pop(k) for k in ("success", "reply", "error") if k in result}
        if cursor_outage_client.RESUME in step.rules:
            result["outcome"] = {k: result.pop(k) for k in (
                "success", "rows", "message", "errorReply", "serverReplies") if k in result}
        if type(plan) is topology_logs.Journal or server_discovery.HEARTBEAT in step.rules:
            project_topology(step, result)
        if "observeCleanup" in step.request:
            native = {k: result.pop(k) for k in ("success", "error") if k in result}
            result["native"] = native
        if "awaitRoutedEvent" in step.request:
            routed_batches(result)
        if "watchUntilInvalidation" in step.request:
            terminal.append(result)
    if terminal:
        catalog_batches(terminal)
    if plan.name.startswith(transaction_selection.PREFIX):
        hosts = [e["host"] for step, out in zip(steps, observations, strict=True)
                 if step.command == "find" and step.request.get("observeTxnHost")
                 for e in out.get("events", []) if e.get("name") == "find" and "host" in e]
        observations[-1].update(readHosts=sorted(set(hosts)), reads=len(hosts))
    return observations
