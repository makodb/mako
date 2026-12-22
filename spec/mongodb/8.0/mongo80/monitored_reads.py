"""Published command-monitoring reads and a generated-key connection example."""

from dataclasses import replace

from . import apm, query, stable_client
from .client import Client
from .crud_programs import located, seed
from .terms import Bind, Contains, Kind, Long, Number, Ref, SameInteger, ok, require


def malformed(c, args, index, extra, *, database="contract"):
    require(args == {"filter": {"$or": True}}, "reviewed malformed logical filter")
    cmd = {"find": c.collection, **args}
    code = SameInteger(Ref("filterError", Kind.INTEGER))
    error = Contains({"domain": "server", "code": code, "message": Kind.NONEMPTY})
    reply = Contains({"ok": Number(0), "code": code, "errmsg": Kind.NONEMPTY})
    c.call("find_with_opts", args, ("client.apm_filter", *extra), [cmd],
           success=False, error=error, errorReply=reply, rows=[])
    failure = Contains({**reply.fields, "code": Bind("filterError", Kind.INTEGER)})
    call = stable_client.annotate(located(c.calls.pop(), database), None)
    c.calls.append(apm.observe(call, index, failure, failure=error))


def generated(c, arguments):
    document = arguments["document"]
    require(set(arguments) == {"document"} and "_id" not in document, "generated document identity")
    sent = {"_id": Bind("generated", Kind.OBJECT_ID), **document}
    cmd = {"insert": c.collection, "documents": [sent]}
    c.call("insert_one", arguments, ("client.oid", "client.apm_server_id"), [cmd],
           reply=Contains({"insertedCount": 1, "insertedId": Ref("generated")}))
    observed = apm.observe(stable_client.annotate(c.calls.pop(), None), 1, ok(n=Number(1, True)))
    # The accessor binds the id. The public event and result must reuse it.
    fields = observed.expect.fields
    event, = fields["events"]
    row = {"_id": Ref("generated"), **document}
    command = replace(event["command"], fields={**cmd, "documents": [row]})
    after = {**fields, "events": [{**event, "command": command}]}
    c.calls.append(replace(observed, expect=replace(observed.expect, fields=after)))
    return row


def successful(c, args):
    options = dict(args)
    selector = options.pop("filter")
    rule = "client.apm_find"
    if options.get("returnKey"):
        require(not selector and options == {"sort": {"_id": 1}, "showRecordId": True, "returnKey": True}
                and len(c.data) == 5, "published primary-key coverage only")
        # Compute the key projection from the ordered primary index. No hint is sent.
        c.find(selector, sort=options["sort"], hint={"_id": 1}, returnKey=True)
        rule = "client.apm_keys"
    else:
        logical = dict(options)
        if "maxTimeMS" in logical or "comment" in logical:
            require(logical.pop("maxTimeMS", None) == 6000 and logical.pop("comment", None) == "test",
                    "published time budget and comment")
            # Prove that every input sort tuple is distinct. The core selector
            # requires a final key, which cannot affect this order or the wire.
            query.order(list(c.data.values()), logical["sort"], set(), allow_unique=True)
            logical["sort"] = {**logical["sort"], "_id": 1}
        c.find(selector, **logical)
    call = c.calls.pop()
    request = {**call.request, "opts": options}
    first, *later = call.expect.fields["events"]
    cmd = {"find": c.collection, **args}
    for key in ("batchSize", "skip", "maxTimeMS"):
        if key in cmd:
            cmd[key] = Number(cmd[key], True)
    started = [{**first, "command": replace(first["command"], fields=cmd)}]
    rows = call.expect.fields["rows"]
    namespace = "contract." + c.collection
    size = options.get("batchSize", len(rows))
    cursor_id = Bind("cursor", Kind.LIVE_CURSOR) if later else Long(0)
    reply = ok(cursor=Contains({"id": cursor_id, "ns": namespace, "firstBatch": rows[:size]}))
    more = ()
    if later:
        require(len(later) == 1 and size < len(rows) <= 2 * size, "one continuation")
        next_cmd = later[0]["command"]
        fields = {**next_cmd.fields, "getMore": Ref("cursor", Kind.LIVE_CURSOR)}
        started.append({**later[0], "command": replace(next_cmd, fields=fields)})
        more = (ok(cursor=Contains({"id": Long(0), "ns": namespace, "nextBatch": rows[size:]})),)
        rule = "client.apm_more"
    result = replace(call.expect, fields={**call.expect.fields, "events": started})
    call = stable_client.annotate(replace(call, request=request, expect=result), None)
    c.calls.append(apm.observe(call, 1, reply, more=more, rules=(rule,)))


def published(vector):
    require(set(vector) == {"suite", "testIndex", "documents", "operations"}
            and type(vector["testIndex"]) is int and vector["testIndex"] >= 0, "monitoring inputs only")
    c = Client("observed_" + vector["suite"] + "_" + str(vector["testIndex"]))
    seed(c, vector["documents"])
    c.calls[0] = stable_client.annotate(c.calls[0], None)
    c.calls.extend(apm.start())
    ops = vector["operations"]
    require(ops and all(set(op) == {"name", "arguments"} for op in ops)
            and ops[-1]["name"] == "find", "find operation inputs only")
    args = ops[-1]["arguments"]
    if vector["suite"] == "server-connection-id":
        require(len(ops) == 2 and ops[0]["name"] == "insertOne" and not c.data, "one initial insert")
        row = generated(c, ops[0]["arguments"])
        malformed(c, args, 2, ("client.apm_server_id",))
        read = {"find": c.collection, "filter": {}}
        c.call("find_with_opts", {"filter": {}}, ("client.find", "client.oid"), [read], rows=[row])
        cursor = Contains({"id": Long(0), "ns": "contract." + c.collection, "firstBatch": [row]})
        c.calls.append(apm.observe(stable_client.annotate(c.calls.pop(), None), 3, ok(cursor=cursor)))
        c.calls.append(apm.registration(apm.INSTALL, clear=True))
    else:
        require(vector["suite"] == "find" and len(ops) == 1, "monitored read suite")
        if "$or" in args["filter"]:
            malformed(c, args, 1, ())
        else:
            successful(c, args)
        c.calls.append(apm.registration(apm.INSTALL, clear=True))
    return c.finish()
