"""Monitored ping, adjacent collection write groups and both unacknowledged bulks."""

from copy import deepcopy
from dataclasses import dataclass, replace

from . import apm, bulk_client, collection_bulk, stable_client, writes
from .client import Call, Client, ClientHistory, event
from .crud_programs import seed
from .terms import Contains, Elements, IfPresent, Kind, Long, Number, ok, require


PREFIX = "command-logging-and-monitoring/monitoring/"
PING = "command"
MIXED = "bulkWrite"
SILENT = "unacknowledgedBulkWrite"
CLIENT = "unacknowledged-client-bulkWrite"
SUITES = (PING, MIXED, SILENT, CLIENT)
RULE = "client.apm_command"
GROUP = "client.apm_groups"
DISPATCH = "client.apm_unack"
DRAIN = "client.apm_after"
OBSERVED = {RULE, GROUP, DISPATCH}
W0 = {"w": 0}


@dataclass(frozen=True)
class ClientDefault(ClientHistory):
    """Carry the reviewed connection-string option into the adapter and digest."""
    uri_w: int = 0


def setup(name, documents, *, client_default=False):
    c = Client("observed_" + name.replace("-", "_"))
    seed(c, documents)
    call, = c.calls
    if client_default:
        # The fixture must be acknowledged independently of the tested operation.
        concern = {"writeConcern": {"w": 1}}
        sent, = call.expect.fields["events"]
        cmd = sent["command"]
        sent = {**sent, "command": replace(cmd, fields={**cmd.fields, **concern})}
        call = replace(call, request={**call.request, "opts": concern},
                       expect=replace(call.expect, fields={**call.expect.fields, "events": [sent]}))
    c.calls[0] = stable_client.annotate(call, None)
    c.calls.extend(apm.start())
    return c


def ping(c, arguments):
    require(arguments == {"commandName": "ping", "command": {"ping": 1}}, "monitored database ping")
    request = {"api": "mongoc_database_command_simple", "database": "contract",
               "command": arguments["command"]}
    result = Contains({"success": True, "events": [event(arguments["command"])], "reply": ok()}, ("error",))
    call = Call(("client.monitor", RULE), "ping", request, result)
    c.calls.append(apm.observe(stable_client.annotate(call, None), 1, ok()))


def bulk_local(api, request, **result):
    prefix = collection_bulk.PREFIX
    rule = "client.collection_batch" if api in (collection_bulk.CREATE, prefix + "destroy") else "client.collection_append"
    return Call((rule,), None, {"api": api, **request},
                Contains({"events": [], **result}, ("error", "message", "invalidArgument")))


def collection(c, args, unacknowledged):
    """A single call can dispatch two commands with the same operation id."""
    prefix = collection_bulk.PREFIX

    def local(api, request, **result):
        c.calls.append(bulk_local(api, request, **result))

    require(set(args) == ({"ordered", "requests"} if unacknowledged else {"requests"})
            and args.get("ordered", True) is not unacknowledged, "collection bulk options")
    first, *later = args["requests"]
    require(set(first) == {"insertOne"} and set(first["insertOne"]) == {"document"}, "insert group first")
    document = first["insertOne"]["document"]
    created = {"collection": c.collection, "opts": {}}
    if unacknowledged:
        created.update(collectionWriteConcern=W0, opts={"ordered": False})
    local(collection_bulk.CREATE, created, **({"acknowledged": False} if unacknowledged else {}), created=True)
    local(prefix + "insert_with_opts", {"document": document, "opts": {}}, queued=True)
    command = {"insert": c.collection, "documents": [document], "ordered": not unacknowledged}
    more = ()
    if unacknowledged:
        require(not later and type(document.get("_id")) is str, "one unacknowledged insert")
        events = [event({**command, "writeConcern": W0}, ("lsid", "txnNumber"))]
        public, reply, rule = {}, {"ok": 1}, DISPATCH
    else:
        reply = writes.insert(c.data, command, set())
        require("writeErrors" not in reply.fields, "successful insert group")
        change, = later
        require(set(change) == {"updateOne"} and set(change["updateOne"]) == {"filter", "update"},
                "one update group")
        op = change["updateOne"]
        stmt = {"q": op["filter"], "u": op["update"]}
        local(prefix + "update_one_with_opts", {"selector": stmt["q"], "document": stmt["u"], "opts": {}},
              queued=True)
        update = {"update": c.collection, "updates": [stmt]}
        modified = writes.update(c.data, update, set())
        require("writeErrors" not in modified.fields and "upserted" not in modified.fields, "successful update")
        sent = {**stmt, "upsert": IfPresent(False), "multi": IfPresent(False)}
        events = [event(command), event({"update": c.collection, "updates": [sent], "ordered": True})]
        public = Contains({"nInserted": reply.fields["n"].value, "nMatched": modified.fields["n"].value,
                           "nModified": modified.fields["nModified"].value, "nUpserted": 0, "nRemoved": 0,
                           "writeErrors": []}, ("writeConcernErrors", "upserted"))
        more, rule = (modified,), GROUP
    result = Contains({"events": events, "server": Kind.POSITIVE, "reply": public}, ("code", "error", "message"))
    execute = Call(("client.monitor", rule), "insert", {"api": prefix + "execute"}, result)
    c.calls.append(apm.observe(stable_client.annotate(execute, None), 1, reply, more=more))
    local(prefix + "destroy", {})


def client(c, arguments):
    require(set(arguments) == {"models", "ordered"} and arguments["ordered"] is False,
            "unordered client bulk inputs")
    before, after = arguments["models"]
    require(set(before) == {"insertOne"} and set(after) == {"updateOne"}, "mixed client bulk")
    ns = "contract." + c.collection
    models = []
    for model in arguments["models"]:
        (name, values), = model.items()
        require(values["namespace"] == "command-monitoring-tests.test", "one reviewed namespace")
        models.append({name: {**values, "namespace": ns}})
    # Prove order independence with both serializations. Neither schedule
    # changes the unordered operation requested from the C driver.
    state = {ns: c.data}
    result = []
    for ordering in (models, models[::-1]):
        trial, updated = bulk_client.execute(state, {"models": ordering, "ordered": True})
        require(trial.expect.fields["success"], "no unordered write conflicts")
        result.append(updated[ns])
    require(result[0] == result[1], "mixed client writes must commute")
    c.data = result[0]
    namespaces = {}
    ops = [bulk_client.translate(item, namespaces) for item in models]
    cmd = {"bulkWrite": 1, "ordered": False, "errorsOnly": True, "ops": ops,
           "nsInfo": [{"ns": key} for key in namespaces], "writeConcern": W0}
    sent = {"name": "bulkWrite", "database": "admin", "command": Contains(cmd, ("lsid", "txnNumber"))}
    expected = Contains({"success": True, "events": [sent]}, ("error", "result", "exception"))
    req = {"api": "mongoc_bulkwrite_execute", "ordered": False, "models": models}
    call = Call(("client.monitor", "client.bulk_models", DISPATCH), "bulkWrite", req, expected)
    c.calls.append(apm.observe(stable_client.annotate(call, None), 1, {"ok": 1}))


def follow(c, args, *, exact):
    require(args == {"filter": {}}, "published empty filter without additional options")
    if exact:
        rows = [c.data[k] for k in c.data]
    else:
        # The published collection case requires only a successful read.
        # Do not infer an acknowledged count from w=0.
        require(len(c.data) == 1, "one known unaffected seed row")
        rows = Elements(Kind.DOCUMENT, minimum=1, some=next(iter(c.data.values())))
    c.call("find_with_opts", args, ("client.find", DRAIN), [{"find": c.collection, **args}], rows=rows)
    reply = ok(cursor=Contains({"id": Long(0), "ns": "contract." + c.collection, "firstBatch": rows}))
    c.calls.append(apm.observe(stable_client.annotate(c.calls.pop(), None), 2, reply))


def published(vector):
    require(set(vector) == {"suite", "testIndex", "documents", "arguments"}
            and vector["suite"] in SUITES and type(vector["testIndex"]) is int
            and vector["testIndex"] == 0 and vector["documents"], "monitored command inputs")
    suite = vector["suite"]
    c = setup(suite, deepcopy(vector["documents"]), client_default=suite == CLIENT)
    primary, *later = vector["arguments"]
    if suite == PING:
        ping(c, primary)
    elif suite == CLIENT:
        client(c, primary)
    else:
        collection(c, primary, suite == SILENT)
    if suite in (SILENT, CLIENT):
        read, = later
        follow(c, read, exact=suite == CLIENT)
    else:
        require(not later, "single monitored operation")
    return ClientDefault("driver-" + c.name, tuple(c.calls)) if suite == CLIENT else c.finish()
