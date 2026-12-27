"""The bounded command retry machine for retryable overload labels."""

from copy import deepcopy
from dataclasses import replace

from . import api_programs, estimated, overload_bulk as bulk, overload_catalog as catalog, retry_writes
from .atomic_client import AtomicClient
from .client import Call, event
from .terms import Bind, CollectionOf, Contains, Kind, Long, NamespaceIn, Number, Ref, Sample, ok, require


PREFIX = "backpressure/"
LOOP = "backpressure-retry-loop"
MAX = "backpressure-retry-max-attempts"
MORE = "getMore-retried"
POOL = "backpressure-connection-checkin"
LABELS = ("RetryableError", "SystemOverloadedError")
WRITES = (*retry_writes.SINGLE, *retry_writes.MULTI)
READS = ("find", "findOne", "estimatedDocumentCount", "countDocuments", "aggregate", "distinct")
RETRY = "client.overload_retry"
EVENTS = "client.overload_events"
READ = "client.overload_read"
WRITE = "client.overload_write"
RUN = "client.overload_run"
ONE = "client.overload_one"
CONTINUE = "client.overload_more"
WATCH = "client.overload_watch"
CHECKOUT = "client.overload_checkout"
RULES = frozenset((RETRY, EVENTS, READ, WRITE, RUN, ONE, CONTINUE, WATCH, CHECKOUT,
                   catalog.LIST, catalog.SESSION, catalog.BUILD, catalog.REMOVE, catalog.VERIFY,
                   bulk.CLIENT, bulk.COLLECTION))


def schedule(fault, name, enabled, *, transaction=False):
    """Only overload retries apply to the labelled fixture command error."""
    mode = fault["mode"]
    payload = fault["data"]
    require(set(fault) == {"configureFailPoint", "mode", "data"}
            and fault["configureFailPoint"] == "failCommand"
            and payload == {"failCommands": [name], "errorCode": 112 if transaction else 2,
                            "errorLabels": list(LABELS)}
            and type(payload["errorCode"]) is int, "labelled command interruption")
    require(type(enabled) is bool, "explicit retry eligibility")
    if mode == "alwaysOn":
        failures = None
    else:
        failures = mode["times"]
        require(type(failures) is int and 1 <= failures <= 2 and mode == {"times": failures},
                "limited interruption")
    maximum = 2 if enabled else 0
    error = {"error": {"ok": 0, "code": payload["errorCode"], "errmsg": "injected command interruption",
                       "errorLabels": payload["errorLabels"]}}
    actions = []
    for attempt in range(1 + maximum):
        if failures == attempt:
            return actions, True
        actions.append(deepcopy(error))
    return actions, False


def notifications(events, actions, offset=0):
    result = []
    for i, command in enumerate(events):
        key = f"overloadRequest{i}"
        name = command["name"]
        result.append({"phase": "started", "commandName": name, "requestId": Bind(key, Kind.INT64)})
        end = {"phase": "succeeded", "commandName": name, "requestId": Ref(key)}
        if offset <= i < offset + len(actions):
            end.update(phase="failed", failure=Contains(actions[i - offset]["error"]))
        result.append(end)
    return result


def transform(step, row, rule):
    reads, writes = row["options"].get("retryReads", True), row["options"].get("retryWrites", True)
    enabled = {READ: reads, WRITE: writes, RUN: reads and writes}[rule]
    actions, success = schedule(row["fault"], step.command, enabled)
    source, = step.expect.fields["events"]
    events = []
    for i in range(len(actions) + int(success)):
        item = source
        if row["operation"] in WRITES:
            numbered = writes and row["operation"] in retry_writes.SINGLE
            item = retry_writes.attempt(source, i != 0, numbered=numbered)
        events.append(item)
    options = {"observeAttempts": True, "overloadFaults": actions}
    result = {"events": events, "attemptEvents": notifications(events, actions), "overloadApplied": actions}
    if success:
        require(step.expect.fields["success"], "valid final operation")
        outcome = Contains({**step.expect.fields, **result}, step.expect.absent)
        base = step.rules
    else:
        error = Contains({"domain": "server", "message": Kind.NONEMPTY, "code": actions[-1]["error"]["code"]})
        if "count" in step.expect.fields:
            result["count"] = Long(-1)
        if "rows" in step.expect.fields:
            result["rows"] = []
        outcome = Contains({"success": False, **result, "error": error})
        base = ("client.monitor",)
        base += tuple(key for key in step.rules
                      if key in (ONE, catalog.LIST, catalog.SESSION, catalog.BUILD, catalog.REMOVE))
    return replace(step, request={**step.request, **options}, expect=outcome,
                   rules=(*base, RETRY, EVENTS, rule))


def operation(c, row):
    name, args = row["operation"], row["arguments"]
    if name in catalog.INDEX_WRITES:
        catalog.write(c, row)
        return WRITE
    if name in catalog.CASES and catalog.CASES[name][0] == row["scope"]:
        catalog.read(c, row)
        return READ
    if row["scope"] == "database":
        require(name == "runCommand" and args == {"command": {"ping": 1}, "commandName": "ping"},
                "generic ping")
        cmd = args["command"]
        request = {"api": "mongoc_database_command_with_opts", "database": "contract", "command": cmd,
                   "collection": c.collection}
        result = Contains({"success": True, "events": [event(cmd)], "reply": ok()}, ("error",))
        c.calls.append(Call(("client.monitor",), "ping", request, result))
        return RUN
    require(row["scope"] == "collection", "collection operation")
    if name in WRITES:
        if name == "insertMany":
            args = {**args, "ordered": True}
        retry_writes.operation(c, name, args)
        return WRITE
    if name == "aggregate":
        if args["pipeline"]:
            require(args == {"pipeline": [{"$out": "output"}]}, "output stage")
            stages = [{"$out": c.collection + "_result"}]
            cmd = {"aggregate": c.collection, "pipeline": stages, "cursor": {}}
            c.call("aggregate", {"pipeline": stages, "opts": {}}, ("client.aggregate",), [cmd], rows=[])
            return WRITE
        c.aggregate([])
    elif name == "find":
        c.find(args["filter"])
    elif name == "findOne":
        opts = {"limit": 1, "singleBatch": True}
        cmd = {"find": c.collection, "filter": args["filter"], **opts}
        require(args == {"filter": {}}, "unfiltered lookup")
        c.call("find_with_opts", {"filter": {}, "opts": opts}, (ONE,), [cmd],
               absent=("batchSize",), rows=list(c.data.values())[:1])
    elif name == "countDocuments":
        c.count(args["filter"])
    elif name == "estimatedDocumentCount":
        c.calls.append(estimated.estimate(c.collection, args, len(c.data)))
    elif name == "distinct":
        api_programs.distinct(c, args, None)
    else:
        require(False, "unknown overloaded operation")
    return READ


def continuation(row):
    c = AtomicClient(f"overload_more_{row['testIndex']}")
    args = row["arguments"]
    require(row["operation"] == "find" and row["documents"] == [{"a": 1}, {"a": 2}, {"a": 3}]
            and args in ({"batchSize": 2, "filter": {}}, {"batchSize": 2, "filter": {}, "sort": {"a": 1}}),
            "three distinct rows and one continuation")
    docs = [{"_id": i, **doc} for i, doc in enumerate(row["documents"], 1)]
    c.insert(docs, many=True)
    actions, success = schedule(row["fault"], "getMore", True)
    require(success == ("sort" in args), "ordered success or arbitrary interrupted prefix")
    opts = {k: v for k, v in args.items() if k != "filter"}
    query = {"find": c.collection, **args, "batchSize": Number(2, True),
             "lsid": {"id": Bind("overloadSession", Kind.UUID4)}}
    session = {"id": Ref("overloadSession", Kind.UUID4)}
    cursor = Ref("overloadCursor", Kind.LIVE_CURSOR)
    more = event({"getMore": cursor, "collection": c.collection, "batchSize": Long(2), "lsid": session})
    events = [event(query)] + [more] * (len(actions) + int(success))
    if not success:
        events.append(event({"killCursors": c.collection, "cursors": [cursor], "lsid": session}))
    attempts = notifications(events, actions, offset=1)
    ns = "contract." + c.collection
    attempts[1].update(id=Bind(cursor.name, cursor.kind), ns=ns, count=2)
    # Bind the server's cursor ID before checking getMore and cleanup.
    fields = {"success": success, "attemptEvents": attempts, "events": events,
              "overloadApplied": ["send", *actions]}
    if success:
        attempts[-1].update(id=Long(0), ns=ns, count=1)
        fields.update(rows=sorted(docs, key=lambda doc: doc["a"]))
    else:
        fields.update(rows=Sample(docs, 2), error=Contains({"domain": "server", "code": 2,
                                                          "message": Kind.NONEMPTY}),
                      errorReply=Contains(actions[-1]["error"]))
    request = {"api": "mongoc_collection_find_with_opts", "collection": c.collection, "filter": {}, "opts": opts,
               "observeAttempts": True, "observeAttemptCursor": True, "overloadFaults": ["send", *actions]}
    rules = ("client.monitor", "client.find", "client.more", CONTINUE, EVENTS, RETRY)
    c.calls.append(Call(rules, "find", request, Contains(fields, ("error",) if success else ())))
    c.find({}, sort={"_id": 1})
    return replace(c.finish(), profile="replica", retry_reads=True, retry_writes=True)


def watch(c, row):
    scope = row["scope"]
    require(scope in ("client", "database", "collection") and row["arguments"] == {"pipeline": []},
            "one public watch scope without options")
    db = "admin" if scope == "client" else "contract"
    stage = {"allChangesForCluster": True} if scope == "client" else {}
    cmd = {"aggregate": c.collection if scope == "collection" else 1, "cursor": {},
           "pipeline": [{"$changeStream": stage}]}
    req = {"api": f"mongoc_{scope}_watch", "pipeline": [], "opts": {}, "observeAttempts": True,
           "observeAttemptCursor": True}
    if scope == "collection":
        req["collection"] = c.collection
    elif scope == "database":
        req["database"] = db
    actions, success = schedule(row["fault"], "aggregate", row["options"].get("retryReads", True))
    req["overloadFaults"] = actions
    events = []
    session = Ref("watchSession", Kind.UUID4)
    for i in range(len(actions) + int(success)):
        owner = session if i else Bind(session.name, session.kind)
        events.append({**event({**cmd, "lsid": {"id": owner}}), "database": db})
    attempts = notifications(events, actions)
    checks = {"events": [], "success": True, "hasError": not success}
    close = []
    if success:
        ns = db + "." + c.collection if scope == "collection" else Bind("watchNamespace", NamespaceIn(db))
        handle = Ref("watchCursor", Kind.LIVE_CURSOR)
        attempts[-1] = Contains({**attempts[-1], "id": Bind(handle.name, handle.kind), "ns": ns,
                                 "count": 0, "postBatchResumeToken": Kind.TOKEN})
        collection = c.collection if scope == "collection" else CollectionOf(Ref("watchNamespace"), db)
        kill = {"killCursors": collection, "cursors": [handle], "lsid": {"id": session}}
        close = [{**event(kill), "database": db}]
    else:
        checks.update(domain="server", code=2, message=Kind.NONEMPTY, reply=Contains(actions[-1]["error"]))
    # A watch returns an owned handle even if initialization failed.
    opened = Contains({"success": True, "events": events, "attemptEvents": attempts,
                       "overloadApplied": actions}, ("error",))
    c.calls.append(Call(("client.monitor", WATCH, RETRY, EVENTS, READ), "aggregate", req, opened))
    status = Contains(checks, ("message", "reply", "domain", "code") if success else ())
    c.calls.append(Call(("client.stream_status" if success else "client.stream_error",), None,
                        {"api": "mongoc_change_stream_error_document"}, status))
    rules = ("client.monitor", "client.stream_close") if success else ("client.stream_error",)
    c.calls.append(Call(rules, "killCursors" if success else None, {"api": "mongoc_change_stream_destroy"},
                        Contains({"events": close, "success": True}, ("error",))))


def compile_program(row):
    suite = row["suite"]
    if suite == MORE:
        return continuation(row)
    if suite == POOL:
        require(row["operation"] == "find" and row["arguments"] == {"filter": {}} and not row["options"]
                and row["fault"]["mode"] == "alwaysOn", "one perpetual find interruption")
        c = AtomicClient("overload_checkout")
        c.find({})
        call = transform(c.calls[-1], row, READ)
        c.calls[-1] = replace(call, rules=(*call.rules, CHECKOUT))
        return replace(c.finish(), profile="replica", retry_reads=True, retry_writes=True)
    require(suite in (LOOP, MAX) and (row["fault"]["mode"] == "alwaysOn") == (suite == MAX),
            "bounded overload fixture")
    opts = row["options"]
    require(opts in ({}, {"retryReads": False}, {"retryWrites": False})
            and all(type(v) is bool for v in opts.values()), "published client options")
    tag = "loop" if suite == LOOP else "max"
    c = AtomicClient(f"overload_{tag}_{row['testIndex']}")
    if row["operation"] == "bulkWrite":
        c.collection = "c_cb_" + c.name
    if row["documents"]:
        c.insert(deepcopy(row["documents"]), many=True)
    else:
        cmd = {"create": c.collection}
        c.call("write_command_with_opts", {"command": cmd}, ("client.write_command",), [cmd], reply=ok())
    initial = deepcopy(c.data)
    if "setup" in row:
        require(row["operation"] == "dropIndex" and suite == LOOP, "one preparatory index")
        catalog.build(c, row["setup"])
    if row["operation"] in (*bulk.NAMES, "createChangeStream"):
        if row["operation"] in bulk.NAMES:
            bulk.compile_batch(c, row, schedule, notifications, (RETRY, EVENTS, WRITE))
        else:
            watch(c, row)
        c.find({}, sort={"_id": 1})
        return replace(c.finish(), profile="replica", retry_reads=opts.get("retryReads", True),
                       retry_writes=opts.get("retryWrites", True))
    if suite == MAX:
        # No request can reach storage. Derive only command shape without
        # assuming an order or applying a write to the actual seeded rows.
        c.data = {}
    rule = operation(c, row)
    call = transform(c.calls[-1], row, rule)
    c.calls[-1] = call
    if not call.expect.fields["success"]:
        c.data = initial
    if row["operation"] in catalog.INDEX_WRITES:
        catalog.verify(c, row, call.expect.fields["success"])
    c.find({}, sort={"_id": 1})
    plan = replace(c.finish(), profile="replica", retry_reads=opts.get("retryReads", True),
                   retry_writes=opts.get("retryWrites", True))
    return catalog.private_collections(plan) if call.command == "listCollections" else plan
