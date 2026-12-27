"""Supplement public C operations with individual helpers exposed by another driver."""

from dataclasses import dataclass

from . import causal_programs, concern_catalog, concern_errors, concern_files, fail_points, grid_ids
from . import grid_retries as grid, overload, pin_faults, pin_statements, pinning, server_faults, server_retries
from . import map_reduce, server_routers
from .pool_events import Check
from .terms import Bind, Binary, Contains, IfPresent, Kind, Labels, Long, Metric, Ref, ok, require

SUITE = "driver-helpers"
DOWNLOAD = "client.helper_download"
DISABLED = "client.helper_no_retry"
GRID_DB = "retryable-reads-tests"
RENAME = "client.helper_rename"
FILE_CONCERN = "client.helper_file_concern"
DROP_CONCERN = "client.helper_drop_concern"
CAUSAL = "client.helper_causal_drop"
PRESSURE = "client.helper_pressure"
RETRY_READ = "client.helper_retry_pool_read"
RETRY_WRITE = "client.helper_retry_pool_write"
TRANSACTION_POOL = "client.helper_transaction_pool"
POOL_CONTROL = "client.helper_pool_control"
CUSTOM_ERROR = "client.helper_callback_error"
CUSTOM_VALUE = "client.helper_callback_value"
RUST = frozenset((PRESSURE, RETRY_READ, RETRY_WRITE, TRANSACTION_POOL, POOL_CONTROL))
INTERRUPTED = "client.helper_interrupted"
MAP_CONCERN = "client.helper_map_concern"
EQUALITY = "gridfs/unified/queries-use-eq"
WRITES = "causal_consistency/causal-consistency-write-commands"
BUCKET = ("fs.files", "fs.chunks")


@dataclass(frozen=True)
class Program:
    name: str
    steps: tuple[Check, ...]
    profile: str
    suite: str
    index: int


def grid_cases():
    return [c for c in grid.cases() if c.named or not c.enabled]


def download(case):
    require(case in grid_cases(), "published public download helper")
    named = case.named
    req = {"database": GRID_DB, "seed": dict(zip(("fs.files", "fs.chunks"),
           grid.documents(grid.FILES[:1]), strict=True)), "options": {} if case.enabled else {"retryReads": False}}
    req.update({"filename": grid.FIRST.filename} if named else {"id": grid.FIRST.id})
    success = case.count < 1 + int(case.enabled)
    selector = {"filename": req["filename"]} if named else {"_id": {"$eq": req["id"]}}
    metadata = {"databaseName": GRID_DB, "command": Contains({"find": "fs.files", "filter": selector})}
    started = [metadata] * (1 + int(bool(case.count) and case.enabled))
    if success:
        started.append({"databaseName": GRID_DB, "command": Contains({"find": "fs.chunks"})})
    expect = {"clients": [True] if case.enabled else [True, False], "events": started,
              "bytes": Binary(grid.FIRST.data if success else b""),
              "result": "success" if success else {"code": case.code} if case.code else "network"}
    if case.count:
        data = {"errorCode": case.code} if case.code else {"closeConnection": True}
        req.update(install=server_retries.fail("find", case.count, **data), off=server_faults.OFF)
        baseline = Bind("entries", Kind.NONNEGATIVE)
        count = Metric(Ref(baseline.name, baseline.kind), case.count)
        expect.update(install=ok(count=baseline), off=ok(count=count))
    rules = ((DOWNLOAD,) if named else ()) + (() if case.enabled else (DISABLED,))
    profile = server_faults.PROFILE if case.count else "replica"
    return Program("helper-" + case.name, (Check("find", req, rules, expect),),
                   profile, case.suite, case.index)


def rename(index):
    require(type(index) is int and index in (2, 5), "published literal GridFS identifier")
    case = grid_ids.CASES[index]
    files, chunks = grid_ids.documents()
    target = grid_ids.LITERAL if case.missing else grid_ids.FIRST.id
    req = {"database": "gridfs-tests", "seed": dict(zip(BUCKET, (files, chunks), strict=True)),
           "operation": "rename", "arguments": {"id": target, "newFilename": case.filename}}
    statement = Contains({"q": {"_id": {"$eq": target}}, "u": {"$set": {"filename": case.filename}},
                          "multi": IfPresent(False), "upsert": IfPresent(False)})
    remaining = [{**f, "filename": case.filename} if f["_id"] == target else f for f in files]
    expect = {"result": "missing" if case.missing else "success", "files": remaining, "chunks": chunks,
              "events": [{"databaseName": req["database"],
                          "command": Contains({"update": "fs.files", "updates": [statement]})}]}
    return Program("helper-" + case.compile().name, (Check("update", req, (RENAME,), expect),),
                   "standalone", EQUALITY, index)


def concern(index):
    require(type(index) is int and 2 <= index <= 5, "published helper write concern example")
    catalog = index == 2
    name = concern_catalog.INDEXES if catalog else concern_files.GRID
    operation = ("dropIndexes", "deleteByName", "rename", "renameByName")[index - 2]
    command = ("dropIndexes", "delete", "update", "update")[index - 2]
    point = server_retries.fail(command, writeConcernError=dict(concern_errors.ERROR))
    req = {"database": concern_errors.DATABASE, "operation": operation, "install": point, "off": server_faults.OFF}
    start = Bind("entries", Kind.NONNEGATIVE)
    expect = {"result": {"writeConcern": concern_errors.ERROR["code"]}, "install": ok(count=start),
              "off": ok(count=Metric(Ref(start.name, start.kind), 1))}
    if catalog:
        rule = DROP_CONCERN
        req.update(collection="coll", index={"keys": {"x": 1}, "name": "x_1"})
        expect.update(created="x_1", indexes=["_id_"])
    else:
        rule = FILE_CONCERN
        args = {"id": concern_files.FIRST.id} if index == 4 else {"filename": concern_files.FIRST.filename}
        if index != 3:
            args["newFilename"] = "newfilename"
        req.update(seed={"fs.files": [concern_files.SEED], "fs.chunks": []}, arguments=args)
        expect.update(files=[] if index == 3 else [{**concern_files.SEED, "filename": args["newFilename"]}], chunks=[])
    step = Check(command, req, (rule,), expect)
    return Program("helper-concern-" + operation, (step,), fail_points.PROFILE, concern_errors.PREFIX + name, index)


def causal_drop():
    docs = [{"_id": i, "x": 11 * i} for i in (1, 2, 3)]
    req = {"database": "causal-consistency-tests", "collection": "test", "documents": docs,
           "index": {"keys": causal_programs.INDEX, "name": "x_1"}, "filter": {"_id": 1},
           "options": {"retryWrites": False}, "session": {"causalConsistency": True}}
    session = Bind("session", Kind.UUID)
    first = Contains({"find": req["collection"], "filter": req["filter"], "lsid": {"id": session}})
    last = Contains({"dropIndexes": req["collection"], "index": "*", "lsid": {"id": Ref(session.name)}})
    expect = {"result": "success", "rows": docs[:1], "created": "x_1", "indexes": ["_id_"],
              "events": [{"databaseName": req["database"], "command": cmd} for cmd in (first, last)]}
    step = Check("dropIndexes", req, (CAUSAL,), expect)
    return Program("helper-causal-dropIndexes", (step,), "replica", WRITES, 15)


def overload_cases():
    for operation, cmd, first, maximum in (("findOne", "find", 29, 14), ("listIndexNames", "listIndexes", 33, 16),
                                            ("dropIndexes", "dropIndexes", 63, 31)):
        for suite, index, disabled in ((overload.LOOP, first, False), (overload.LOOP, first + 1, True),
                                       (overload.MAX, maximum, False)):
            suffix = "Writes" if cmd == "dropIndexes" else "Reads"
            retry = "retry" + suffix
            options = {retry: False} if disabled else {}
            point = server_retries.fail(cmd, 1 if disabled else 2, errorCode=2, errorLabels=list(overload.LABELS))
            if suite == overload.MAX:
                point["mode"] = "alwaysOn"
            yield {"suite": suite, "testIndex": index, "operation": operation, "scope": "collection",
                   "arguments": {"filter": {}} if cmd == "find" else {}, "options": options, "fault": point,
                   "client": f"client_{retry}_false" if disabled else "client",
                   "documents": [] if suite == overload.LOOP else [{"_id": 1, "x": 11}, {"_id": 2, "x": 22}]}


def pressure(vector):
    require(vector in overload_cases(), "published overload helper")
    command, = vector["fault"]["data"]["failCommands"]
    actions, success = overload.schedule(vector["fault"], command, not vector["options"])
    req = {"database": "retryable-writes-tests", "collection": "coll", "off": server_faults.OFF,
           "install": vector["fault"], "documents": vector["documents"],
           **{k: vector[k] for k in ("operation", "arguments", "options")}}
    error = {"domain": "server", "code": vector["fault"]["data"]["errorCode"], "labels": Labels(overload.LABELS)}
    events = []
    for i in range(len(actions) + int(success)):
        request = Bind(f"request{i}", Kind.INTEGER)
        events.append({"phase": "started", "commandName": command, "requestId": request})
        end = {"phase": "succeeded", "commandName": command, "requestId": Ref(request.name)}
        if i < len(actions):
            end.update(phase="failed", error=error)
        events.append(end)
    result = {"success": success, "events": events}
    if success:
        result["value"] = ["_id_"] if command == "listIndexes" else None
    else:
        result["error"] = error
    start = Bind("entries", Kind.NONNEGATIVE)
    count = Metric(Ref(start.name, start.kind), len(actions))
    expect = {"install": ok(count=start), "off": ok(count=count), "operation": result,
              "indexes": ["_id_"], "documents": req["documents"]}
    step = Check(command, req, (PRESSURE,), expect)
    primary = overload.compile_program(vector)
    return Program("helper-" + primary.name, (step,), server_faults.PROFILE,
                   overload.PREFIX + vector["suite"], vector["testIndex"])


def pool_retry(read):
    """The published CMAP events require a client that exposes checkout failures."""
    from . import retry_pool
    source = retry_pool.history(read)
    point, off = (s.request["command"] for s in source.steps if s.request.get("failPointControl"))
    command = "find" if read else "insert"
    rule = RETRY_READ if read else RETRY_WRITE
    docs = [{"_id": 1}, {"_id": 2}]
    options = {"maxPoolSize": 1, "retryReads" if read else "retryWrites": True}
    req = {"database": "retry_pool", "collection": command + "_workers", "install": point, "off": off,
           "documents": docs if read else [], "operation": command + "One", "options": options,
           "arguments": {"workers": docs}}
    events = []
    for i in range(3):
        key = f"request{i}"
        events.append({"phase": "started", "commandName": command, "requestId": Bind(key, Kind.INTEGER)})
        end = {"phase": "succeeded", "commandName": command, "requestId": Ref(key)}
        if not i:
            error = {"domain": "server", "code": 91}
            if not read:
                error["labels"] = Labels(("RetryableWriteError",))
            end.update(phase="failed", error=Contains(error))
        events.append(end)
    workers = [{"success": True, "value": d if read else d["_id"]} for d in docs]
    cmap = ["checkedOut", "cleared", "failedConnection", "checkedOut", "checkedOut"]
    result = {"workers": workers, "events": events, "cmap": cmap}
    start = Bind("entries", Kind.NONNEGATIVE)
    expect = {"install": ok(count=start), "off": ok(count=Metric(Ref(start.name, start.kind), 1)),
              "operation": result, "indexes": ["_id_"], "documents": docs}
    step = Check(command, req, (rule,), expect)
    return Program("helper-retry-pool-" + command, (step,), server_faults.PROFILE, source.suite, source.index)


def queued_read(transaction):
    """One connection, two checkouts and a failed read before the second dispatch."""
    require(type(transaction) is bool, "transaction or ordinary explicit session")
    held = pool_retry(True).steps[0].request
    docs = [{"_id": 1}, {"_id": 2}]
    req = {"database": "transaction_pool", "collection": "queued_read", "documents": docs,
           "install": held["install"], "off": held["off"], "operation": "queuedFind",
           "options": {"maxPoolSize": 1, "retryReads": False},
           "arguments": {"inTransaction": transaction, "first": docs[0], "waiting": docs[1]}}
    error = Contains({"domain": "server", "code": 91})
    wanted = ("TransientTransactionError",)
    labels = Labels(wanted) if transaction else Labels((), wanted)
    workers = [{"success": False, "error": error},
               {"success": False, "error": {"domain": "poolCleared", "labels": labels}}]
    events = [{"phase": "started", "commandName": "find", "requestId": Bind("read", Kind.INTEGER)},
              {"phase": "failed", "commandName": "find", "requestId": Ref("read"), "error": error}]
    cmap = ["checkoutStarted", "checkedOut", "checkoutStarted", "cleared", "failedConnection"]
    start = Bind("entries", Kind.NONNEGATIVE)
    expect = {"install": ok(count=start), "off": ok(count=Metric(Ref(start.name, start.kind), 1)),
              "operation": {"workers": workers, "events": events, "cmap": cmap},
              "indexes": ["_id_"], "documents": docs}
    step = Check("find", req, (TRANSACTION_POOL if transaction else POOL_CONTROL,), expect)
    name = "helper-cleared-" + ("transaction" if transaction else "ordinary")
    return Program(name, (step,), server_faults.PROFILE, "transactions/prose/pool", 0 if transaction else 1)


def callback(reject):
    require(type(reject) is bool, "application failure or callback result")
    doc = {"_id": 1, "n": 2}
    req = {"database": "callback", "collection": "values", "document": doc, "reject": reject,
           "value": {"custom": "inserted", "key": 1}, "options": {"retryWrites": False}}
    operation = {"insert": req["collection"], "documents": [doc], "startTransaction": True,
                 "autocommit": False, "txnNumber": Bind("number", Kind.POSITIVE_INT64),
                 "lsid": {"id": Bind("session", Kind.UUID)}}
    command = "abortTransaction" if reject else "commitTransaction"
    end = {command: 1, "autocommit": False, "txnNumber": Ref("number"), "lsid": {"id": Ref("session")}}
    events = [{"databaseName": req["database"], "command": Contains(operation, ("writeConcern",))},
              {"databaseName": "admin", "command": Contains(end, ("startTransaction", "readConcern"))}]
    outcome = {"sameException": True} if reject else {"value": req["value"]}
    expected = {"invocations": [{"sameSession": True, "inTransaction": True, "inserted": 1}],
                "events": events, "inTransaction": False, "result": outcome, "documents": [] if reject else [doc]}
    step = Check("insert", req, (CUSTOM_ERROR if reject else CUSTOM_VALUE,), expected)
    name = "helper-callback-" + ("error" if reject else "value")
    return Program(name, (step,), "replica", "transactions-convenient-api/prose/callback", 0 if reject else 1)


def interruption_input():
    return {"suite": pin_statements.SUITE, "testIndex": 0, "documents": pin_statements.SEED,
            "steps": [{"name": "startTransaction", "arguments": {}},
                      {"name": "insertOne", "arguments": {"document": {"_id": 3}}},
                      {"name": "insertOne", "arguments": {"document": {"_id": 4}}},
                      {"name": pinning.SAMPLE, "arguments": {}},
                      {"name": "commitTransaction", "arguments": {}}],
            "fault": {"failCommands": ["insert"], "errorCode": 11601}}


def interrupted():
    row = interruption_input()
    primary, _ = pin_statements.compile_program(row)
    _, first, second, _, _ = row["steps"]
    documents = [op["arguments"]["document"] for op in (first, second)]
    code = row["fault"]["errorCode"]
    req = {"database": "transaction-tests", "collection": "test", "documents": row["documents"],
           "initialData": {"writeConcern": {"w": "majority"}, "advanceClusterTime": True},
           "inserts": documents, "install": server_retries.fail("insert", errorCode=code),
           "off": server_faults.OFF, "labels": [pin_faults.TRANSIENT, pin_faults.UNKNOWN]}
    events = []
    for i in range(3):
        terminal = i == 2
        command = {"commitTransaction": 1, "recoveryToken": Kind.DOCUMENT} if terminal else {
            "insert": req["collection"], "documents": [documents[i]], "ordered": True}
        command.update(lsid={"id": Ref("lsid") if i else Bind("lsid", Kind.UUID)},
                       txnNumber=Long(1), autocommit=False)
        if i == 0:
            command["startTransaction"] = True
        absent = ("writeConcern", "startTransaction") if i else ("writeConcern", "readConcern")
        events.append({"databaseName": "admin" if terminal else req["database"],
                       "router": Ref("owner") if i else Bind("owner", Kind.POSITIVE),
                       "command": Contains(command, absent)})
    start = Bind("entries", Kind.NONNEGATIVE)
    result = {"code": code, "codeName": pin_faults.CODES[code], "labels": Labels((), tuple(req["labels"]))}
    expect = {"install": ok(count=start), "off": ok(count=Metric(Ref(start.name, start.kind), 1)),
              "clusterTimeAdvanced": True, "insertedId": documents[0]["_id"], "exception": result, "events": events,
              "documents": [*req["documents"], documents[0]]}
    step = Check("insert", req, (INTERRUPTED,), expect)
    return Program("helper-" + primary.name, (step,), server_routers.PROFILE, server_routers.BODY, 0)


def reduction_input():
    return {"suite": concern_files.MAP, "testIndex": 0, "operation": "mapReduce", "command": "mapReduce",
            "arguments": {"map": {"$code": map_reduce.INCREMENT}, "reduce": {"$code": map_reduce.ADD},
                          "out": {"replace": "mapreduce_out"}},
            "concern": concern_errors.ERROR, "skip": 0}


def reduction():
    row = reduction_input()
    primary = concern_files.compile_program(row)
    req = {"database": concern_errors.DATABASE, "collection": "coll", "documents": concern_files.INPUT,
           "install": server_retries.fail(row["command"], writeConcernError=row["concern"]),
           "arguments": row["arguments"], "off": server_faults.OFF}
    count = Bind("entries", Kind.NONNEGATIVE)
    expect = {"install": ok(count=count), "off": ok(count=Metric(Ref(count.name, count.kind), 1)),
              "result": {"writeConcern": row["concern"]["code"]}, "input": req["documents"],
              "output": primary.steps[-1].expect.fields["rows"]}
    return Program("helper-" + primary.name, (Check(row["command"], req, (MAP_CONCERN,), expect),),
                   fail_points.PROFILE, concern_errors.PREFIX + row["suite"], 0)


def unified():
    return ([download(case) for case in grid_cases()] + [rename(i) for i in (2, 5)]
            + [concern(i) for i in range(2, 6)] + [causal_drop()] + [pressure(v) for v in overload_cases()]
            + [interrupted(), reduction()])


def histories():
    from . import heartbeat_prose, monitor_scenarios, selection_prose, timeout_gridfs, timeout_prose
    from . import timeout_streams, timeout_tailable, timeout_transactions, timeout_vault
    from . import budget_options, budget_sessions, catalog_deadlines, dbrefs, generic_commands, oidc_human
    from . import pool_queue
    from . import pool_lifetime
    from . import logical_end
    from . import monitor_deadlines
    from . import socket_deadlines
    from . import search_helpers
    from . import pool_logging
    from . import srv_validators
    from . import srv_rescans
    from . import retry_origin
    from . import selection_waiters
    from . import establishment_limits
    from . import scan_cooldown
    from . import foreground_checks
    from . import overload_options
    from . import prewrite_labels
    from . import service_certificates
    from . import reply_sections
    from . import pool_preparation
    from . import session_identities
    from . import ocsp_paths
    from . import ocsp_staples
    from . import scram_reconnect
    from . import oidc_files
    from . import oidc_providers
    from . import aws_conversation
    from . import aws_refresh
    from . import sfp_connectivity
    from . import read_deadlines, retry_budget, socks_prose
    from . import trace_cursors, trace_errors, trace_fields, trace_prose, trace_tree
    from . import background_auth, catalog_enumeration, lag_prose, ocsp_prose, scram_prose, secondary_seeds, uuid_binary
    return [*unified(), pool_retry(True), pool_retry(False), queued_read(True), queued_read(False),
            callback(True), callback(False), selection_prose.program(), *heartbeat_prose.histories(),
            *timeout_prose.histories(), *timeout_transactions.histories(), *timeout_gridfs.histories(),
            *timeout_streams.histories(), *timeout_tailable.histories(), *timeout_vault.histories(),
            *oidc_human.histories(), *trace_prose.histories(), *socks_prose.histories(),
            *trace_fields.histories(),
            *trace_tree.histories(),
            *trace_errors.histories(),
            *trace_cursors.histories(),
            *catalog_deadlines.histories(),
            *read_deadlines.histories(),
            *budget_options.histories(),
            *budget_sessions.histories(),
            *pool_queue.histories(),
            *pool_lifetime.histories(),
            *logical_end.histories(),
            *monitor_deadlines.histories(),
            *socket_deadlines.histories(),
            *search_helpers.histories(),
            *pool_logging.histories(),
            *srv_validators.histories(),
            *srv_rescans.histories(),
            *retry_origin.histories(),
            *selection_waiters.histories(),
            *establishment_limits.histories(),
            *scan_cooldown.histories(),
            *foreground_checks.histories(),
            *overload_options.histories(),
            *prewrite_labels.histories(),
            *service_certificates.histories(),
            *reply_sections.histories(),
            *pool_preparation.histories(),
            *session_identities.histories(),
            *ocsp_paths.histories(),
            *ocsp_staples.histories(),
            *scram_reconnect.histories(),
            *oidc_files.histories(),
            *oidc_providers.histories(),
            *aws_conversation.histories(),
            *aws_refresh.histories(),
            *sfp_connectivity.histories(),
            *retry_budget.histories(),
            *generic_commands.histories(), *dbrefs.histories(), *lag_prose.histories(), *uuid_binary.histories(),
            *catalog_enumeration.registered(), *ocsp_prose.histories(), *scram_prose.histories(),
            *background_auth.histories(),
            *secondary_seeds.histories(), *monitor_scenarios.histories()]
