"""Published client bulkWrite operations, including their original entity bindings."""

import json

from mongo80 import qe_bulk as b, queryable as q
import published_queryable as qe


FILE = q.vault.ROOT + "client-bulkWrite-qe.json"


def entities(inputs):
    auto = {"keyVaultNamespace": q.vault.DB + "." + q.vault.COLL,
            "kmsProviders": {"local": {"key": inputs[0]["local"]}}}
    yield {"client": {"id": "client0", "observeEvents": ["commandStartedEvent", "commandSucceededEvent"],
                      "autoEncryptOpts": auto}}
    for i, db, coll in ((0, b.DB, b.COLL), (1, q.vault.DB, q.vault.COLL), (2, b.DB, b.COLL)):
        if i == 1:
            yield {"client": {"id": "client1", "observeEvents": ["commandStartedEvent"]}}
        yield {"database": {"id": "database" + str(i), "client": "client1" if i == 2 else "client0",
                            "databaseName": db}}
        # The published (unused) collection1 is attached to database0.
        yield {"collection": {"id": "collection" + str(i), "database": "database2" if i == 2 else "database0",
                              "collectionName": coll}}


def test(example):
    operations = []
    write = {"object": "client0", "name": "clientBulkWrite", "arguments": {"models": list(example.models())}}
    if example.multiple:
        operations.append(dict(write, expectError={"isError": True, "errorContains": b.MESSAGE}))
        name = "with multiple replace fails"
    else:
        name = "replaceOne"
        operations.append({"object": "collection0", "name": "insertMany", "arguments": {"documents": example.rows()}})
        operations.append(dict(write, expectResult=example.counts()))
        rows = example.rows(final=True)
        operations.append({"object": "collection0", "name": "find", "arguments": {"filter": {b.CASE.path: 44}},
                           "expectResult": [rows[0]]})
        raw = [{"_id": row["_id"], b.CASE.path: {"$$type": "binData"}, q.SAFE: {"$$type": "array"}} for row in rows]
        operations.append({"object": "collection2", "name": "find", "arguments": {"filter": {}}, "expectResult": raw})
    return {"description": "client bulkWrite QE " + name, "operations": operations}


def cases(inputs, root=None):
    requirements = [{"minServerVersion": "8.0", "topologies": ["replicaset", "sharded", "load-balanced"],
                     "serverless": "forbid", "csfle": {"minLibmongocryptVersion": "1.10.0"}}]
    initial = [{"databaseName": q.vault.DB, "collectionName": q.vault.COLL, "documents": [b.key(inputs)]},
               {"databaseName": b.DB, "collectionName": b.COLL, "documents": [],
                "createOptions": {"encryptedFields": b.CASE.fields}}]
    examples = [b.Example(False), b.Example(True)]
    model = qe.ejson({"description": "client bulkWrite with queryable encryption", "schemaVersion": "1.25",
                      "runOnRequirements": requirements, "_yamlAnchors": {"namespace": b.NS},
                      "createEntities": list(entities(inputs)), "initialData": initial, "tests": list(map(test, examples))})
    if root is not None:
        qe.v.exact(json.loads((root / "src/libmongoc/tests/json" / FILE).read_bytes()), model)
    for i, example in enumerate(examples):
        yield {"suite": FILE, "testIndex": i, "model": "qe_bulk", "requires": ["automaticQueryAnalysis"],
               "fileRequirements": requirements, "createEntities": model["createEntities"],
               "initialData": model["initialData"], **model["tests"][i],
               "explicitHistory": "qe-" + example.name, "explicitCheck": "clientBulkWrite"}
