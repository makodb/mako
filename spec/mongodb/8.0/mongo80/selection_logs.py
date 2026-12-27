"""Public C pool lifecycle, discovery barriers and server-selection messages."""

from dataclasses import dataclass, replace

from . import collection_bulk, command_logs as log, monitored_batches, replica, stable_client
from .client import Call, ClientHistory
from .terms import Bind, Contains, Elements, Kind, Long, Ref, require


ROOT = "server_selection/logging/"
PROFILES = {"standalone": "standalone", "sharded": replica.ROUTER,
            "replica-set": replica.VOTERS, "operation-id": "standalone"}
APPLICATION = "loggingClient"
URI = {"retryWrites": False, "heartbeatFrequencyMS": 500, "serverSelectionTimeoutMS": 2000}
PREF = {"mode": "Secondary", "tagSets": [{"nonexistenttag": "a"}]}
POOL = "mongoc_client_pool_"
INSTALL = "client.selection_pool"
READY = "client.selection_ready"
CHOSEN = "client.selection_chosen"
REJECT = "client.selection_tags"
BEGIN = "Server selection started"
SUCCESS = "Server selection succeeded"
WAIT = "Waiting for suitable server to become available"
FAIL = "Server selection failed"


@dataclass(frozen=True)
class Selection(ClientHistory):
    application: str | None = APPLICATION
    selection_timeout_ms: int = URI["serverSelectionTimeoutMS"]
    heartbeat_ms: int = URI["heartbeatFrequencyMS"]


def local(method, rule=INSTALL, result=None, **kwargs):
    fields = {"events": [], "logs": [], "success": True, **(result or {})}
    return Call((rule,), None, {"api": POOL + method, **kwargs}, Contains(fields, ("error",)))


def open_pool():
    return [local(name) for name in ("new_with_error", "set_error_api", "set_apm_callbacks",
                                     "set_structured_log_opts")]


def close_pool():
    return [local("push"), local("destroy")]


def discover(profile):
    topology, role, count = {"standalone": ("Single", "Standalone", 2),
                             replica.ROUTER: ("Sharded", "Mongos", 2),
                             replica.VOTERS: ("ReplicaSetWithPrimary", "RSPrimary", 4)}[profile]
    changed = {"type": Kind.NONEMPTY}
    result = {"topologies": Elements(changed, minimum=count, some={"type": topology}),
              "descriptions": Elements(changed, minimum=1, some={"type": role})}
    return local("pop", READY, result, waitFor="topology", count=count)


def entry(message, operation, operation_id, *, selector=Kind.DOCUMENT):
    fields = {"message": message, "selector": selector,
              "operation": operation, "topologyDescription": Kind.NONEMPTY}
    if operation_id is not None:
        fields["operationId"] = operation_id
    if message == SUCCESS:
        fields.update(serverHost=Kind.NONEMPTY, serverPort=Kind.POSITIVE)
    elif message == WAIT:
        fields.update(remainingTimeMS=Kind.COUNTER)
    elif message == FAIL:
        fields.update(failure=Kind.DOCUMENT)
    else:
        require(message == BEGIN, "selection message")
    waiting = message == WAIT
    calls = {log.ENTRY + "get_component": 2, log.COMPONENT: "serverSelection",
             log.ENTRY + "get_level": 6 if waiting else 7,
             log.LEVEL: "Informational" if waiting else "Debug",
             log.ENTRY + "get_message_string": message, log.DATA: Contains(fields, log.CONTEXT)}
    return {"calls": calls, "parsed": {}}


def selected(command, database, request, rules, result, absent):
    name = next(iter(command))
    started = {"name": name, "database": database, "operationId": Bind("op", Kind.INT64),
               "command": Contains(command)}
    logs = [entry(message, name, Ref("op", Kind.INT64)) for message in (BEGIN, SUCCESS)]
    fields = {"events": [started], "logs": logs, **result}
    return stable_client.annotate(Call(("client.monitor", CHOSEN, *rules), name, request,
                                       Contains(fields, absent)), None)


def bulk_setup(collection, document):
    def local_call(api, request, **kw):
        return monitored_batches.bulk_local(api, request, logs=[], **kw)
    prefix = collection_bulk.PREFIX
    return [local_call(collection_bulk.CREATE, request={"collection": collection, "opts": {}}, created=True),
            local_call(prefix + "insert_with_opts", request={"document": document, "opts": {}}, queued=True)]


def bulk_cleanup():
    return monitored_batches.bulk_local(collection_bulk.PREFIX + "destroy", {}, logs=[])


def insert(collection, operation):
    method, args = operation["name"], operation["arguments"]
    document = {"x": 1}
    sent = {"_id": Bind("created", Kind.OBJECT_ID), **document}
    command = {"insert": collection, "ordered": True, "documents": [sent]}
    if method == "insertOne":
        require(args == {"document": document}, "one published insert")
        req = {"api": "mongoc_collection_insert_one", "collection": collection, **args}
        result = {"success": True, "reply": Contains({"insertedCount": 1, "insertedId": Ref("created")})}
        return [selected(command, "contract", req, ("client.oid",), result, ("error",))]
    if method == "bulkWrite":
        require(args == {"requests": [{"insertOne": {"document": document}}]}, "one bulk insert")
        req = {"api": collection_bulk.PREFIX + "execute"}
        reply = Contains({"nInserted": 1, "nMatched": 0, "nModified": 0, "nUpserted": 0, "nRemoved": 0,
                          "writeErrors": []}, ("writeConcernErrors", "upserted"))
        result = {"server": Kind.POSITIVE, "reply": reply}
        return [*bulk_setup(collection, document),
                selected(command, "contract", req, (), result, ("code", "error", "message")), bulk_cleanup()]
    ns = "logging-tests.server-selection"
    require(method == "clientBulkWrite" and args == {"models": [{"insertOne": {"namespace": ns,
            "document": document}}]}, "one client bulk insert")
    req = {"api": "mongoc_bulkwrite_execute", **args}
    command = {"bulkWrite": 1, "ordered": True, "errorsOnly": True,
               "ops": [{"insert": 0, "document": sent}], "nsInfo": [{"ns": ns}]}
    counts = {key + "Count": Long(int(key == "inserted"))
              for key in ("inserted", "matched", "modified", "upserted", "deleted")}
    return [selected(command, "admin", req, ("client.bulk_counts",),
                     {"success": True, "result": counts}, ("exception",))]


def unsatisfied(collection, operation):
    require(operation == {"name": "find", "arguments": {"filter": {"x": 1}}}, "tagged read")
    selector = Contains({"mode": "secondary", "tags": PREF["tagSets"]})
    logs = [entry(message, "find", None, selector=selector) for message in (BEGIN, WAIT, FAIL)]
    req = {"api": "mongoc_collection_find_with_opts", "collection": collection, **operation["arguments"],
           "secondaryTag": PREF["tagSets"][0], "selectionCheck": True}
    fields = {"events": [], "logs": logs, "success": False, "rows": [],
              "error": Contains({"selectionFailure": True, "message": Kind.NONEMPTY})}
    return Call((REJECT,), None, req, Contains(fields))


def published(vector):
    require(set(vector) - {"preference"} == {"suite", "testIndex", "count", "operation"}
            and type(vector["testIndex"]) is int and type(vector["count"]) is int
            and vector["suite"] in PROFILES, "selection input")
    suite, index = vector["suite"], vector["testIndex"]
    profile = PROFILES[suite]
    operation = vector["operation"]
    require(set(operation) == {"name", "arguments"} and index >= 0, "selection operation")
    collection = "c_selection_" + suite.replace("-", "_") + "_" + str(index)
    ready = discover(profile)
    require(vector["count"] == ready.request["count"], "published topology wait")
    if "preference" in vector:
        require(profile == replica.VOTERS and vector["preference"] == PREF, "published secondary tags")
        steps = [unsatisfied(collection, operation)]
    else:
        steps = insert(collection, operation)
    calls = (*open_pool(), ready, *steps, *close_pool())
    return Selection("driver-selection-" + suite + "-" + str(index), calls, profile,
                     application=None if profile == replica.VOTERS else APPLICATION)
