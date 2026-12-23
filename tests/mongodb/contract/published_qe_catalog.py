"""Trace the ten published catalog-helper scenarios, including every observation."""

from mongo80 import qe_catalog as c, queryable as q
import published_qe_fields as fields
import published_queryable as qe


CASE = "CreateCollection"
TITLES = ("state collections and index are created", "default state collection names are applied",
          "drop removes all state collections", "CreateCollection without encryptedFields.",
          "CreateCollection from encryptedFieldsMap.", "CreateCollection from encryptedFields.",
          "DropCollection from encryptedFieldsMap", "DropCollection from encryptedFields",
          "DropCollection from remote encryptedFields", "encryptedFields are consulted for metadata collection names")


def entities():
    aws = {name: {"$$placeholder": 1} for name in ("accessKeyId", "secretAccessKey")}
    for i, mapping in enumerate(c.MAPS):
        client = f"client{i}"
        db = "db" + (str(i) if i else "")
        auto = {"keyVaultNamespace": q.vault.DB + "." + q.vault.COLL, "kmsProviders": {"aws": aws},
                "encryptedFieldsMap": mapping}
        yield {"client": {"id": client, "autoEncryptOpts": auto, "observeEvents": ["commandStartedEvent"]}}
        yield {"database": {"id": db, "client": client, "databaseName": q.DB}}
        if not i:
            yield {"collection": {"id": "coll", "database": db, "collectionName": q.COLL}}


def test(case):
    db = "db" + (str(case.owner) if case.owner else "")
    operations, events = [], []

    def call(step):
        args = {"collection": step.request["collection"], **step.request["opts"]}
        method = {"mongoc_collection_drop_with_opts": "dropCollection",
                  "mongoc_database_create_collection": "createCollection"}[step.request["api"]]
        op = {"name": method, "object": db, "arguments": args}
        if step.expect.fields["success"] is False:
            op["expectError"] = {"errorContains": c.MESSAGE}
        operations.append(op)
        for ev in step.expect.fields["events"]:
            events.append({"commandStartedEvent": {"commandName": ev["name"], "databaseName": ev["database"],
                                                    "command": ev["command"].fields}})

    def check(name, exists=True, *, index=False, obj="testRunner"):
        method = "assert" + ("Index" if index else "Collection") + ("" if exists else "Not") + "Exists"
        args = {"databaseName": q.DB, "collectionName": name}
        if index:
            args["indexName"] = q.INDEX["name"]
        operations.append({"name": method, "object": obj, "arguments": args})

    call(case.drop())
    if case.i != 6:
        call(case.create())
        if case.i == 3:
            check(c.PLAIN)
        elif case.i != 9:
            esc, ecoc = case.states
            check(esc)
            check(f"enxcol_.{c.COLL}.ecc", False)
            check(ecoc)
            check(c.COLL)
            check(c.COLL, index=True)
    if case.i in (2, 7, 8):
        call(case.drop(final=True))
        if case.i != 2:
            check(esc, False)
        check(ecoc, False)
        check(c.COLL, False)
        if case.i == 2:
            check(c.COLL, False, index=True, obj=db)
    result = {"description": TITLES[case.i], "operations": operations}
    if case.i != 9:
        result["expectEvents"] = [{"client": f"client{case.owner}", "events": events}]
    return qe.ejson(result)


def projection():
    return {"description": "fle2v2-" + CASE, "schemaVersion": "1.25", "runOnRequirements": fields.requirements(CASE),
            "createEntities": qe.ejson(list(entities())), "tests": [test(c.Case(i)) for i in range(10)]}


def cases(root=None):
    model = projection()
    if root is not None:
        qe.v.exact(model, fields.read(root, CASE))
    for i, item in enumerate(model["tests"]):
        yield {"suite": q.vault.ROOT + "fle2v2-" + CASE + ".json", "testIndex": i,
               "model": "qe_catalog", "requires": ["automaticQueryAnalysis", "awsKmsOptions"],
               "fileRequirements": model["runOnRequirements"], "createEntities": model["createEntities"], **item,
               "explicitHistory": f"qe-catalog-{i}", "explicitCheck": "collectionHelpers"}
