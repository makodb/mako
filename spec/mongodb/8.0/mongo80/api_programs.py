"""C-driver Stable API programs. Source assertions are checked outside the model."""

from copy import deepcopy
from dataclasses import replace

from . import bulk_client, collection_bulk, estimated, query, replica, session_store, stable, stable_client
from .atomic_client import AtomicClient
from .client import Call, example_call
from .session_client import SessionClient
from .transaction_client import TransactionClient
from .terms import Bag, Contains, Kind, TextIncludes, ok, require


def strict_error(message=Kind.NONEMPTY):
    return Contains({"domain": "server", "code": stable.ERRORS["api.strict"][0], "message": message})


def local(name, docs, pipeline, rejection):
    require(pipeline == [{"$listLocalSessions": {}}, {"$limit": 1}], "one local session")
    c = SessionClient(name)
    c.start()
    c.insert(docs, many=True)
    c.end()
    cmd = {"aggregate": 1, "pipeline": pipeline, "cursor": {}}
    request = {"api": "mongoc_database_aggregate", "collection": "unused",
               "database": "admin", "pipeline": pipeline, "opts": {}}
    started = {"database": "admin", "name": "aggregate", "command": Contains(cmd)}
    expected = {"events": [started], "success": rejection is None}
    if rejection:
        expected.update(error=strict_error(), errorReply=stable.error(rejection), rows=[])
    else:
        expected["rows"] = [session_store.record(Kind.UUID, Kind.BINARY)]
    outcome = Contains(expected, () if rejection else ("error", "errorReply"))
    c.calls.append(Call(("client.monitor", "client.api_sessions"), "aggregate", request, outcome))
    reader = AtomicClient(name)
    reader.data = c.data
    reader.find({}, sort={"_id": 1})
    c.calls.extend(reader.calls)
    return replace(c.finish(), profile=replica.STORE)


def distinct(c, args, rejection):
    require(set(args) == {"fieldName", "filter"} and args["filter"] == {}, "unfiltered distinct")
    cmd = {"distinct": c.collection, "key": args["fieldName"], "query": args["filter"]}
    result = {}
    if rejection:
        message = TextIncludes(("command distinct is not in API Version 1",))
        result.update(reply=stable.error(rejection), error=strict_error(message))
    else:
        values = query.distinct(c.data.values(), args["fieldName"], None, set())
        result.update(reply=ok(values=Bag(values)))
    c.call("read_command_with_opts", {"command": cmd}, ("client.api_distinct",),
           [cmd], success=not rejection, **result)


def collection(name, vector, args, rejection):
    c = AtomicClient(name)
    c.insert(vector["documents"], many=True)
    method = vector["operation"]
    if method == "clientBulkWrite":
        namespace = "contract." + c.collection
        for model in args["models"]:
            [action] = model.values()
            require(action["namespace"] == vector["namespace"], "versioned bulk namespace")
            action["namespace"] = namespace
        call, states = bulk_client.execute({namespace: c.data}, args, None)
        c.calls.append(call)
        c.data = states[namespace]
    elif method == "distinct":
        distinct(c, args, rejection)
    elif method == "find":
        c.find(args.pop("filter"), **args)
    elif method == "estimatedDocumentCount":
        c.calls.append(estimated.estimate(c.collection, args, len(c.data)))
    elif method == "replaceOne":
        query.fields(args, ["filter", "replacement", "upsert"])
        require(args["upsert"] is True, "published replacement upsert")
        c.update(args["filter"], args["replacement"], replace=True, upsert=True)
    elif method.startswith("findOneAnd"):
        c.modify(method, args)
    else:
        example_call(c, method, args)
    c.find({}, sort={"_id": 1})
    return c.finish()


def published(vector, catalog):
    require(set(vector) == {"strict", "testIndex", "operation", "owner", "documents", "namespace",
                            "arguments", "serverApi"}, "versioned operation inputs")
    config = vector["serverApi"]
    strict = vector["strict"]
    flag = "strict" if strict else "deprecationErrors"
    require(type(strict) is bool and config == {"version": "1", flag: True}
            and type(vector["testIndex"]) is int and vector["testIndex"] >= 0, "published declaration")
    params = stable_client.api_fields(config).fields
    allowed = {r["symbol"] for r in catalog if r["role"] == "dbcommand" and r["v1"]}
    excluded = {r["symbol"] for r in catalog if r["role"] == "pipeline" and not r["v1"]}
    name = "v1_" + flag + "_" + str(vector["testIndex"])
    docs, method = vector["documents"], vector["operation"]
    args = deepcopy(vector["arguments"])
    owner = vector["owner"]
    require(owner == ("client" if method == "clientBulkWrite" else "collection")
            or owner == "admin" and method == "aggregate", "versioned owner")
    if owner == "admin":
        query.fields(args, ["pipeline"])
        denied = stable.classify({"aggregate": 1, **args}, params, allowed, excluded)
        plan = local(name, docs, args["pipeline"], denied)
    elif method == "bulkWrite":
        plan = collection_bulk.published({"suite": name, "testIndex": vector["testIndex"],
                                          "documents": docs, "arguments": args})
    else:
        denied = stable.classify({"distinct": 1}, params, allowed, excluded) if method == "distinct" else None
        plan = collection(name, vector, args, denied)

    # Each selected operation is followed by one independent sorted read.
    # A batch also releases its handle before that read.
    observed = [i for i, call in enumerate(plan.steps) if call.expect.fields["events"]]
    require(len(observed) == 3 and plan.steps[observed[-1]].command == "find", "seed, operation and read")
    steps = [stable_client.configure(config)]
    for index, call in enumerate(plan.steps):
        call = stable_client.annotate(call, config)
        if index == observed[1]:
            call = replace(call, rules=(*call.rules, "client.api_program"))
        for event in call.expect.fields["events"]:
            error = stable.classify(event["command"].fields, params, allowed, excluded)
            require(bool(error) == (call.expect.fields.get("success") is False), "API membership and result")
        steps.append(call)
    return replace(plan, steps=tuple(steps))


def transaction(vector):
    require(set(vector) == {"serverApi", "documents", "inserts", "finish"}
            and vector["serverApi"] == {"version": "1"}
            and vector["finish"] in ("commitTransaction", "abortTransaction")
            and len(vector["inserts"]) == 2, "versioned transaction inputs")
    action = vector["finish"]
    c = TransactionClient("v1_" + action, start=False)
    c.insert(vector["documents"], many=True)
    c.start()
    c.begin(w=None)
    for document in vector["inserts"]:
        c.insert([document])
    c.complete(action == "commitTransaction")
    c.inspect()
    c.end()
    c.find({}, sort={"_id": 1})
    config = vector["serverApi"]
    steps = [stable_client.configure(config)]
    for call in c.calls:
        annotated = stable_client.annotate(call, config)
        if set(call.rules).intersection({"client.txn_first", "client.txn_next", "client.txn_commit", "client.txn_abort"}):
            annotated = replace(annotated, rules=(*annotated.rules, "client.api_transaction"))
        steps.append(annotated)
    return replace(c.finish(), steps=tuple(steps))


def histories(vectors, catalog):
    return [published(vector, catalog) for vector in vectors]
