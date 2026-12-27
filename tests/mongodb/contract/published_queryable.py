"""Bind the public explicit QE insert example to both independent clients."""

import base64
import json

from mongo80 import queryable as q
from mongo80.terms import Contains, Kind, Long
import published_vault as v


FILE = q.vault.ROOT + "fle2v2-BypassQueryAnalysis"
REQUIREMENTS = [{"minServerVersion": "7.0.0", "serverless": "forbid",
                 "topologies": ["replicaset", "sharded", "load-balanced"],
                 "csfle": {"minLibmongocryptVersion": "1.15.1"}}]
CHECKS = ["explicitEncryption", "bypassQueryAnalysis", "commandStartedEvents", "operationResults", "storedTags"]


def ejson(x):
    if type(x) is Contains:
        return ejson(x.fields)
    if type(x) is Long:
        return {"$numberLong": str(x)}
    if x is Kind.ENCRYPTED:
        return {"$$type": "binData"}
    if type(x) is list:
        return [ejson(val) for val in x]
    if type(x) is dict:
        if "keyMaterial" in x and "masterKey" in x and type(x.get("status")) is int:
            return v.ejson(x)
        return {k: ejson(val) for k, val in x.items()}
    return v.ejson(x)


def read(root):
    return json.loads((root / "src/libmongoc/tests/json" / (FILE + ".json")).read_bytes())


def inputs(root):
    source = read(root)
    auto = source["createEntities"][0]["client"]["autoEncryptOpts"]
    doc = source["tests"][0]["operations"][0]["arguments"]["document"]
    return [{"local": auto["kmsProviders"]["local"]["key"],
             "documents": source["initialData"][0]["documents"], "indexed": doc[q.INDEXED]}]


def entities(master):
    opts = {"keyVaultNamespace": q.vault.DB + "." + q.vault.COLL,
            "kmsProviders": {"local": {"key": base64.b64encode(master.data).decode("ascii")}},
            "bypassQueryAnalysis": True}
    clients = [{"id": "client0", "autoEncryptOpts": opts, "observeEvents": ["commandStartedEvent"]}, {"id": "client1"}]
    for client, label in zip(clients, ("encrypted", "unencrypted"), strict=True):
        yield {"client": client}
        yield {"database": {"id": label + "DB", "databaseName": q.DB, "client": client["id"]}}
        yield {"collection": {"id": label + "Coll", "database": label + "DB", "collectionName": q.COLL}}


def projection(plan):
    _, _, fill, create, *rest = plan.steps
    opts = {s.request["api"]: s.request for s in rest if s.request.get("queryable")}
    if opts[q.OPTS + "set_bypass_query_analysis"]["bypassQueryAnalysis"] is not True:
        raise ValueError("explicit QE requires bypassQueryAnalysis")
    master = opts[q.OPTS + "set_kms_providers"]["providers"]["local"]["key"]
    seed = [{**v.NAMESPACE, "documents": fill.request["command"]["documents"]},
            {"databaseName": q.DB, "collectionName": q.COLL, "documents": [], "createOptions": create.request["opts"]}]
    events, operations = [], []
    for s in rest:
        if s.command is None:
            continue
        fields, req = s.expect.fields, s.request
        plain = req.get("clientSlot") == 1
        op = {"object": "unencryptedColl" if plain else "encryptedColl"}
        if "document" in req:
            op.update(name="insertOne", arguments={"document": req["document"]})
        else:
            op.update(name="find", arguments={"filter": req["filter"]}, expectResult=fields["rows"])
        operations.append(op)
        if not plain:
            for event in fields["events"]:
                # libmongoc runner.c excludes this specific metadata event
                # from the published sequence. The C history requires it.
                if event["name"] == "listCollections" and event["database"] == q.vault.DB:
                    v.exact(event["command"].fields, q.vault_metadata()["command"].fields)
                    continue
                item = {"command": event["command"].fields, "commandName": event["name"]}
                events.append({"commandStartedEvent": item})
    test = {"operations": operations, "expectEvents": [{"client": "client0", "events": events}]}
    return ejson({"schemaVersion": "1.25", "runOnRequirements": REQUIREMENTS, "createEntities": list(entities(master)),
                  "initialData": seed, "tests": [test]})


def extract(root, rows):
    source = read(root)
    del source["description"]
    del source["tests"][0]["description"]
    plan = q.bypass(rows)
    v.exact(source, projection(plan))
    return [{"suite": FILE, "testIndex": 0, "history": plan.name, "status": "checked", "assertions": CHECKS}]


def selected(row):
    return row.get("suite") == FILE + ".json"


def linked(row):
    if (not selected(row) or type(row.get("testIndex")) is not int or row["testIndex"] != 0
            or row.get("gate") != "conditional" or row.get("ordinary") != []
            or row.get("topologies") != ["load-balanced", "replicaset", "sharded"]
            or row.get("testRequirements") is not None or row.get("history") != "qe-published-bypass"
            or row.get("checked") != CHECKS or row.get("operations") != ["insertOne", "find", "find"]):
        raise ValueError("wrong explicit QE source")
    v.exact(row.get("fileRequirements"), REQUIREMENTS)
    return row["history"]


def disposition(row, site):
    linked(row)
    group = "/tests/0/expectEvents/0"
    expected = {"/tests/0/operations/0": ("success", "insertOne"),
                "/tests/0/operations/1/expectResult": ("result", "find"),
                "/tests/0/operations/2/expectResult": ("result", "find"),
                group: ("eventGroups", "client0")}
    for j in range(4):
        expected[f"{group}/events/{j}"] = ("events", "commandStartedEvent")
    kind = site["kind"]
    if (expected.get(site["path"]) != (kind, site["subject"])
            or kind in ("eventGroups", "events") and site.get("channel") != "command"
            or kind == "eventGroups" and (site.get("count") != 4 or site.get("ignoreExtra") is not False)):
        raise ValueError("unreviewed QE assertion")
    return "modeled", "explicitQE/" + kind
