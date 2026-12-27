"""Structured command logs from single-client libmongoc handlers."""

from dataclasses import replace

from . import apm, collection_bulk, monitored_batches, monitored_reads, query, stable_client, writes
from .client import Call, event
from .terms import Bind, Contains, IfPresent, Kind, Long, Number, Ref, SameInteger, ok, require


ROOT = "command-logging-and-monitoring/logging/"
COMMAND = "command"
SERVER = "server-connection-id"
SERVICE = "service-id"
SILENT = "unacknowledged-write"
BULK = "operation-id"
SUITES = (COMMAND, SERVER, SERVICE, SILENT, BULK)
OPTIONS = "mongoc_structured_log_opts_"
SET = "mongoc_client_set_structured_log_opts"
ENTRY = "mongoc_structured_log_entry_"
DATA = ENTRY + "message_as_bson"
COMPONENT = "mongoc_structured_log_get_component_name"
LEVEL = "mongoc_structured_log_get_level_name"
CONFIGURE = "client.log_setup"
OBSERVE = "client.log_pair"
REJECT = "client.log_failed"
UNACK = "client.log_unack"
GROUPS = "client.log_bulk"
DRIVER = "client.log_driver_id"
RULES = {CONFIGURE, OBSERVE, REJECT, UNACK, GROUPS, DRIVER}
LENGTH = 4096
CONTEXT = ("trace_id", "span_id", "trace_flags")


def local(api, result=None, **kwargs):
    body = {"success": True, "events": [], **(result or {})}
    return Call((CONFIGURE,), None, {"api": api, **kwargs}, Contains(body, ("error",)))


def install():
    return [local(OPTIONS + "new"),
            local(OPTIONS + "set_handler"),
            local(OPTIONS + "set_max_level_for_all_components", level="emergency"),
            local(OPTIONS + "set_max_level_for_component", component="command", level="debug"),
            local(OPTIONS + "get_max_level_for_component", {"level": 7}, component="command"),
            local(OPTIONS + "set_max_document_length", length=LENGTH),
            local(OPTIONS + "get_max_document_length", {"length": Long(LENGTH)}),
            local(SET),
            local(OPTIONS + "destroy")]


def entry(phase, data, parsed):
    calls = {ENTRY + "get_level": 7, ENTRY + "get_component": 0,
             LEVEL: "Debug", COMPONENT: "command", ENTRY + "get_message_string": "Command " + phase,
             DATA: data}
    return {"calls": calls, "parsed": parsed}


def message(callback, *, command=None, silent=False, driver_id=False):
    """Require request, operation and server identifiers from this call's APM events."""
    phase = callback["phase"]
    prefix = "mongoc_apm_command_" + phase + "_get_"
    calls = callback["calls"]
    request = Ref(calls[prefix + "request_id"].name, Kind.INT64)
    operation = Ref(calls[prefix + "operation_id"].name, Kind.INT64)
    database = calls[prefix + "database_name"]
    fields = {"message": "Command " + phase, "commandName": calls[prefix + "command_name"],
              "databaseName": database, "serverHost": Kind.NONEMPTY, "serverPort": Kind.POSITIVE,
              "serverConnectionId": SameInteger(Ref("connection", Kind.POSITIVE)),
              "requestId": SameInteger(request), "operationId": operation}
    absent = ["serviceId", *CONTEXT]
    if driver_id:
        # The pinned C runner excludes the driver-side CMAP identifier.
        # Validate its type when supplied and keep the presence assertion open.
        fields["driverConnectionId"] = IfPresent(Kind.INTEGER)
    parsed = {}
    if phase == "started":
        fields["command"] = Kind.NONEMPTY
        parsed["command"] = Contains({"$db": database, **(command or {})})
        absent.extend(("durationMS", "reply", "failure"))
    else:
        fields["durationMS"] = Kind.NONNEGATIVE_NUMBER
        absent.append("command")
        if phase == "succeeded":
            fields["reply"] = Kind.NONEMPTY
            parsed["reply"] = {"ok": 1} if silent else Contains({"ok": Number(1)})
            absent.append("failure")
        else:
            require(phase == "failed", "known log completion")
            fields["failure"] = Kind.DOCUMENT
            absent.append("reply")
    return entry(phase, Contains(fields, tuple(absent)), parsed)


def observe(call, *, command=None, silent=False, driver_id=False):
    callbacks = call.expect.fields["callbacks"]
    logs = [message(callback, command=command, silent=silent, driver_id=driver_id) for callback in callbacks]
    rules = [*call.rules, OBSERVE]
    if driver_id:
        rules.append(DRIVER)
    if any(c["phase"] == "failed" for c in callbacks):
        rules.append(REJECT)
    if silent and UNACK not in rules:
        rules.append(UNACK)
    # Keep APM bindings first, even for implementations that log before
    # invoking the event subscriber. Both arrays are copied by the adapter.
    fields = {**call.expect.fields, "logs": logs}
    return replace(call, rules=tuple(rules), request={**call.request, "observeLogs": True},
                   expect=replace(call.expect, fields=fields))


def unacknowledged(c, operation, read):
    args = operation["arguments"]
    require(operation["name"] == "insertOne" and set(args) == {"document"}
            and read == {"name": "find", "arguments": {"filter": {}}}, "published silent insert and read")
    cmd = {"insert": c.collection, "documents": [args["document"]], "ordered": True}
    effect = writes.insert(c.data, cmd, set())
    require("writeErrors" not in effect.fields, "distinct inserted key")
    sent = {**cmd, "writeConcern": monitored_batches.W0}
    request = {**args, "collectionWriteConcern": monitored_batches.W0}
    c.call("insert_one", request, (UNACK,), [sent], absent=("lsid", "txnNumber"), acknowledged=False, reply={})
    call = apm.observe(stable_client.annotate(c.calls.pop(), None), 1, {"ok": 1})
    c.calls.append(observe(call, command={"insert": c.collection}, silent=True))
    command = {"find": c.collection, "filter": {}}
    rows = list(c.data.values())
    c.call("find_with_opts", {"filter": {}}, ("client.find",), [command], rows=rows)
    cursor = Contains({"id": Long(0), "ns": "contract." + c.collection, "firstBatch": rows})
    call = apm.observe(stable_client.annotate(c.calls.pop(), None), 2, ok(cursor=cursor))
    c.calls.append(observe(call, command=command))


def batch(c, operation):
    def local_bulk(api, args, **observations):
        call = monitored_batches.bulk_local(api, {**args, "observeLogs": True}, logs=[], **observations)
        c.calls.append(call)

    require(operation["name"] == "bulkWrite" and set(operation["arguments"]) == {"requests"},
            "default ordered collection bulk")
    prefix = collection_bulk.PREFIX
    local_bulk(collection_bulk.CREATE, {"opts": {}, "collection": c.collection}, created=True)
    requests = operation["arguments"]["requests"]
    if len(requests) == 2:
        add, remove = requests
        require(set(add) == {"insertOne"} and set(add["insertOne"]) == {"document"}
                and set(remove) == {"deleteOne"} and set(remove["deleteOne"]) == {"filter"},
                "insert and delete groups")
        doc, selector = add["insertOne"]["document"], remove["deleteOne"]["filter"]
        matches = query.predicate(selector, set())
        require("_id" not in doc and matches(doc) and not any(matches(r) for r in c.data.values()),
                "only the new document can match")
        local_bulk(prefix + "insert_with_opts", {"document": doc, "opts": {}}, queued=True)
        local_bulk(prefix + "remove_one_with_opts", {"selector": selector, "opts": {}}, queued=True)
        sent = {"_id": Kind.OBJECT_ID, **doc}
        events = [event({"insert": c.collection, "documents": [sent], "ordered": True}),
                  event({"delete": c.collection, "deletes": [{"q": selector, "limit": 1}], "ordered": True})]
        summary = Contains({"nInserted": 1, "nRemoved": 1, "nMatched": 0, "nModified": 0, "nUpserted": 0,
                            "writeErrors": []}, ("writeConcernErrors", "upserted"))
        result = Contains({"server": Kind.POSITIVE, "events": events, "reply": summary},
                          ("error", "code", "message"))
        reply, extra = ok(n=Number(1, True)), {"more": (ok(n=Number(1, True)),)}
    else:
        update, = requests
        require(set(update) == {"updateOne"} and set(update["updateOne"]) == {"filter", "update"},
                "one update group")
        selector, stages = update["updateOne"]["filter"], update["updateOne"]["update"]
        require(stages == [{"$invalidOperator": True}], "published invalid pipeline")
        local_bulk(prefix + "update_one_with_opts",
                   {"selector": selector, "document": stages, "opts": {}}, queued=True)
        stmt = {"q": selector, "u": stages, "multi": IfPresent(False), "upsert": IfPresent(False)}
        events = [event({"update": c.collection, "updates": [stmt], "ordered": True})]
        code = Bind("pipelineError", Kind.POSITIVE)
        linked = SameInteger(Ref(code.name, code.kind))
        reply = Contains({"ok": Number(0), "code": code, "errmsg": Kind.NONEMPTY})
        extra = {"failure": Contains({"domain": "server", "code": linked, "message": Kind.NONEMPTY})}
        result = Contains({"server": Long(0), "events": events, "domain": "server",
                           "code": linked, "message": Kind.NONEMPTY})
    call = Call(("client.monitor", GROUPS), events[0]["name"], {"api": prefix + "execute"}, result)
    c.calls.append(observe(apm.observe(stable_client.annotate(call, None), 1, reply, **extra)))
    local_bulk(prefix + "destroy", {})


def published(vector):
    require(set(vector) == {"suite", "testIndex", "documents", "operations"}
            and vector["suite"] in SUITES and type(vector["testIndex"]) is int and vector["testIndex"] >= 0
            and all(set(o) == {"name", "arguments"} for o in vector["operations"]), "log operation inputs only")
    name = vector["suite"]
    c = monitored_batches.setup("logs_" + name + "_" + str(vector["testIndex"]), vector["documents"])
    c.calls.extend(install())
    ops = vector["operations"]
    if name == BULK:
        operation, = ops
        batch(c, operation)
    elif name == COMMAND:
        op, = ops
        if op["name"] == "runCommand":
            monitored_batches.ping(c, op["arguments"])
            c.calls.append(observe(c.calls.pop(), command=op["arguments"]["command"], driver_id=True))
        else:
            require(op["name"] == "find", "published failing command")
            monitored_reads.malformed(c, op["arguments"], 1, ())
            c.calls.append(observe(c.calls.pop(), command={"find": c.collection}, driver_id=True))
    elif name == SILENT:
        first, second = ops
        unacknowledged(c, first, second)
    else:
        first, second = ops
        require(not c.data and first["name"] == "insertOne" and second["name"] == "find",
                "generated insert and rejection")
        row = monitored_reads.generated(c, first["arguments"])
        c.calls.append(observe(c.calls.pop(), command={"insert": c.collection}))
        monitored_reads.malformed(c, second["arguments"], 2, ("client.apm_server_id",))
        c.calls.append(observe(c.calls.pop(), command={"find": c.collection}))
        # Keep the readback out of the source log window.
        c.calls.append(local(SET, clear=True))
        c.call("find_with_opts", {"filter": {}}, ("client.find", "client.oid"),
               [{"find": c.collection, "filter": {}}], rows=[row])
        cursor = Contains({"id": Long(0), "ns": "contract." + c.collection, "firstBatch": [row]})
        c.calls.append(apm.observe(stable_client.annotate(c.calls.pop(), None), 3, ok(cursor=cursor)))
        return c.finish()
    c.calls.append(local(SET, clear=True))
    return c.finish()
