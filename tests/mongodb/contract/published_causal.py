"""Compile only reviewed causal-consistency writes from the pinned driver."""

import json

from examples import implies
from mongo80 import causal_programs as model
from mongo80.terms import Ref
from unified import eligible


PREFIX = "causal_consistency/causal-consistency-"
METHODS = ("insertOne", "insertMany", "updateOne", "updateMany", "replaceOne", "deleteOne", "deleteMany",
           "findOneAndUpdate", "findOneAndDelete", "findOneAndReplace", "bulkWrite", "createCollection",
           "createIndex", "dropCollection", "dropDatabase", "dropIndexes", "insertOne")
DB = "causal-consistency-tests"
COLL = "test"


def entities(data):
    client, db, coll, session = data["createEntities"]
    initial, = data["initialData"]
    if (data["schemaVersion"] != "1.3" or client != {"client": {
            "id": "client0", "useMultipleMongoses": False, "uriOptions": {"retryWrites": False},
            "observeEvents": ["commandStartedEvent"]}}
            or db != {"database": {"id": "database0", "client": "client0", "databaseName": DB}}
            or coll != {"collection": {"id": "collection0", "database": "database0", "collectionName": COLL}}
            or session != {"session": {"id": "session0", "client": "client0",
                                       "sessionOptions": {"causalConsistency": True}}}
            or initial["databaseName"] != DB or initial["collectionName"] != COLL):
        raise ValueError("unknown causal consistency setup")
    return initial["documents"]


def operations(test, method, first):
    sequence = [] if first else ["find"]
    if method == "createCollection":
        sequence.append("dropCollection")
    sequence.append(method)
    for op, name in zip(test["operations"], sequence, strict=True):
        target = ("database0" if name in ("createCollection", "dropCollection") else
                  "client0" if name in ("clientBulkWrite", "dropDatabase") else "collection0")
        args = dict(op["arguments"])
        if (set(op) - {"name", "object", "arguments", "expectResult"} or op["object"] != target
                or op["name"] != name or args.pop("session") != "session0"):
            raise ValueError("unexpected causal operation or session")
        yield {"name": name, "arguments": args}


def results(test, observed, plan):
    for operation, step in zip(test["operations"], observed, strict=True):
        fields = step.expect.fields
        if not fields.get("success", "client.causal_groups" in step.rules):
            raise ValueError("causal case must succeed")
        if "expectResult" not in operation:
            continue
        expected = operation["expectResult"]
        if operation["name"] == "find":
            actual = fields["rows"]
        elif operation["name"].startswith("findOneAnd"):
            actual = fields["reply"].fields["value"]
        else:
            actual = fields["reply"]
        if type(expected) is dict and set(expected) == {"$$unsetOrMatches"}:
            expected = expected["$$unsetOrMatches"]
        implies(expected, actual, plan.name)


def events(test, observed, plan):
    session, = (s.expect.fields["lsid"]["id"] for s in plan.steps
                if s.request["api"] == "mongoc_client_session_get_lsid")
    collection = next(s.request["collection"] for s in plan.steps if s.command == "insert")
    names = {COLL: collection, model.CREATE: model.AUX, model.DROP: model.DISPOSABLE}
    observer, = test["expectEvents"]
    if observer["client"] != "client0" or set(observer) != {"client", "events"}:
        raise ValueError("unknown causal observer")
    pairs = [(item, reply) for s in observed for item, reply in
             zip(s.expect.fields["events"], s.expect.fields["clocks"], strict=True)]
    prior = None
    for raw, (event, reply) in zip(observer["events"], pairs, strict=True):
        expected = raw["commandStartedEvent"]
        name = event["name"]
        command = dict(expected["command"])
        redacted = command.pop("lsid")
        concern = command.pop("readConcern", None)
        pattern = event["command"]
        if (set(raw) != {"commandStartedEvent"} or set(expected) != {"command", "commandName"}
                or expected["commandName"] != name or next(iter(command)) != name
                or redacted != {"$$sessionLsid": "session0"} or pattern.fields["lsid"] != {"id": Ref(session.name)}
                or "txnNumber" not in pattern.absent):
            raise ValueError("unreviewed causal event")
        for key in (name, "$db"):
            if type(command.get(key)) is str:
                command[key] = names[command[key]]
        implies(command, pattern, plan.name)
        if prior is None:
            if concern != {"$$exists": False} or "readConcern" not in pattern.absent:
                raise ValueError("first operation time must be unset")
        elif (pattern.fields.get("readConcern") != {"afterClusterTime": Ref(prior.name)}
              or concern != {"afterClusterTime": {"$$exists": True}, "level": {"$$exists": False}}
              and not (concern is None and name == "drop" and command["drop"] == model.AUX)):
            raise ValueError("missing or unsupported causal time")
        prior = reply["operationTime"]


def extract(root):
    for suffix, methods in (("write-commands", METHODS), ("clientBulkWrite", ("clientBulkWrite",))):
        suite = PREFIX + suffix
        data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
        documents = entities(data)
        for i, (test, method) in enumerate(zip(data["tests"], methods, strict=True)):
            if set(test) != {"description", "operations", "expectEvents"} or "replicaset" not in eligible(data, test)["ordinary"]:
                raise ValueError("unsupported causal program")
            ops = list(operations(test, method, i == 16))
            row = {"suite": suite, "testIndex": i, "collection": COLL, "namespace": DB + "." + COLL,
                   "documents": documents, "operations": ops}
            plan = model.program(row)
            observed = [s for s in plan.steps if "observeTimes" in s.request]
            results(test, observed, plan)
            events(test, observed, plan)
            checked = ["commandEvents", "sessionIdentity", "afterClusterTime", "operationStatus"]
            if any("expectResult" in op for op in test["operations"]):
                checked.append("results")
            if method == "dropIndexes":
                checked.append("wildcardCommandOnly")
            yield row, {"suite": suite, "testIndex": i, "status": "checked", "history": plan.name,
                        "assertions": checked}
