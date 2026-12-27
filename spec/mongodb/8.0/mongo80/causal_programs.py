"""Causal writes after an observed read or as the session's first operation."""

from copy import deepcopy
from dataclasses import replace

from . import bulk_client, collection_bulk
from .atomic_client import AtomicClient
from .catalog_client import CatalogClient
from .causal import Clock, cluster
from .causal_client import inspect
from .client import example_call
from .session_client import SessionClient
from .terms import Contains, TimeFloor, Timestamp, require


DB = "contract"
DISPOSABLE = "contract_causal_disposable"
AUX = "c_causal_recreated"
CREATE = "causal-consistency-createCollection-test"
DROP = "causal-consistency-dropDatabase-test"
INDEX = {"x": 1}
DDL = ("createCollection", "dropCollection", "createIndex", "dropIndexes", "dropDatabase")
WRITES = ("insert", "update", "delete", "findAndModify", "bulkWrite",
          "create", "drop", "createIndexes", "dropIndexes", "dropDatabase")


def observe(c, clock):
    """Bind callback times before referring to them in the next event of a bulk."""
    call = c.calls.pop()
    source = call.expect.fields["events"]
    require(c.active is not None and source, "one live session for monitored commands")
    started, replies = [], []
    for event in source:
        require(event["name"] in ("find", *WRITES), "causal command allowlist")
        old = event["command"]
        fields, absent = dict(old.fields), list(old.absent)
        fields["lsid"] = {"id": c.active}
        if "txnNumber" not in absent:
            absent.append("txnNumber")
        if clock.operation:
            fields["$clusterTime"] = cluster(TimeFloor(clock.cluster))
            fields.update(clock.concern())
        else:
            absent.append("readConcern")
        started.append({**event, "command": Contains(fields, tuple(absent))})
        replies.append(clock.observe())
    expected = {"clocks": replies, **call.expect.fields, "events": started}
    request = {**call.request, "observeTimes": True}
    if call.request["api"] != collection_bulk.PREFIX + "execute":
        request["useSession"] = True
    rule = "client.causal_groups" if len(source) > 1 else "client.causal_program"
    rules = tuple(dict.fromkeys((*call.rules, "client.explicit", "client.clock_reply", "client.causal", rule)))
    c.calls.append(replace(call, rules=rules, request=request, expect=replace(call.expect, fields=expected)))
    inspect(c, clock.operation, cluster(clock.cluster))


def ddl(c, method, args, primary):
    if method == "createCollection":
        require(args == {"collection": CREATE}, "specified auxiliary collection")
        CatalogClient.record(c, "database_create_collection", "client.causal_catalog",
                             {"create": AUX}, args={"collection": AUX}, name=AUX)
    elif method == "dropCollection":
        require(args in ({"collection": CREATE}, {"collection": primary}), "one private collection")
        collection = c.collection if args["collection"] == primary else AUX
        CatalogClient.record(c, "collection_drop_with_opts", "client.causal_catalog", {"drop": collection},
                             args={"collection": collection})
        if collection == c.collection:
            c.catalog.transition({"drop": collection}, DB, collection, c.data, set())
    elif method == "dropDatabase":
        require(args == {"database": DROP}, "the disposable database only")
        CatalogClient.record(c, "database_drop_with_opts", "client.causal_catalog",
                             {"dropDatabase": 1, "$db": DISPOSABLE}, args={"database": DISPOSABLE})
        call = c.calls.pop()
        event, = call.expect.fields["events"]
        expected = {**call.expect.fields, "events": [{**event, "database": DISPOSABLE}]}
        c.calls.append(replace(call, expect=replace(call.expect, fields=expected)))
    elif method == "createIndex":
        require(args == {"keys": INDEX, "name": "x_1"}, "one named index")
        command = {"createIndexes": c.collection, "indexes": [{"key": INDEX, "name": args["name"]}]}
        result = c.catalog.transition(command, DB, c.collection, c.data, set())
        models = [{"keys": INDEX, "options": {"name": args["name"]}}]
        CatalogClient.record(c, "collection_create_indexes_with_opts", "client.causal_catalog", command,
                             args={"models": models}, reply=result)
    else:
        require(method == "dropIndexes" and not args, "drop secondary indexes")
        command = {"dropIndexes": c.collection, "index": "*"}
        c.catalog.transition(command, DB, c.collection, c.data, set())
        CatalogClient.record(c, "collection_drop_index_with_opts", "client.causal_wildcard", command,
                             args={"index": "*"})


def dispatch(c, clock, requests):
    require([next(iter(r)) for r in requests] == ["insertOne", "updateOne", "deleteOne"],
            "one ordered insert/update/delete sequence")
    c.record("set_client_session", "batch")
    insert, update, delete = requests
    c.append("insert", doc=insert["insertOne"]["document"], opts={})
    args = update["updateOne"]
    c.append("update_one", args["filter"], args["update"], opts={})
    c.append("remove_one", delete["deleteOne"]["filter"], opts={})
    c.dispatch()
    getter = c.calls.pop()
    observe(c, clock)
    c.calls.append(getter)
    c.record("destroy", "batch")


def program(row):
    operations = deepcopy(row["operations"])
    last = operations[-1]["name"]
    name = "causal_program_" + str(row["testIndex"]) + "_" + last
    c = collection_bulk.CollectionBulk(name) if last == "bulkWrite" else SessionClient(name)
    c.insert(deepcopy(row["documents"]), many=True)
    c.catalog.exists = True
    # Make setup drops deterministic on a private, populated namespace.
    if last in ("createCollection", "dropDatabase"):
        db = DISPOSABLE if last == "dropDatabase" else DB
        aux = CatalogClient("causal_setup")
        aux.record("database_create_collection", "client.causal_catalog", {"create": AUX},
                   args={"database": db, "collection": AUX}, name=AUX)
        setup, = aux.calls
        event, = setup.expect.fields["events"]
        result = {**setup.expect.fields, "events": [{**event, "database": db}]}
        c.calls.append(replace(setup, expect=replace(setup.expect, fields=result)))
    if last == "dropIndexes":
        # Give the wildcard one real secondary index to remove.
        aux = CatalogClient(c.name)
        aux.data, aux.catalog = c.data, c.catalog
        aux.create([{"keys": INDEX}])
        c.calls.extend(aux.calls)
    c.start(causalConsistency=True)
    clock = Clock()
    inspect(c, Timestamp(0), None)
    for operation in operations:
        method, args = operation["name"], operation["arguments"]
        if method == "bulkWrite":
            dispatch(c, clock, args["requests"])
            continue
        if method == "clientBulkWrite":
            action, = args["models"]
            model = action["insertOne"]
            require(model["namespace"] == row["namespace"], "same client bulk namespace")
            namespace = DB + "." + c.collection
            model["namespace"] = namespace
            call, state = bulk_client.execute({namespace: c.data}, args)
            c.calls.append(call)
            c.data = state[namespace]
        elif method in DDL:
            ddl(c, method, args, row["collection"])
        elif method.startswith("findOneAnd"):
            AtomicClient.modify(c, method, args)
        else:
            example_call(c, method, args)
        observe(c, clock)
    c.end()
    c.find({}, sort={"_id": 1})
    return c.finish()
