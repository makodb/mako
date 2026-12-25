"""Generate the three published creation and validator suites."""

import json

from mongo80 import qe_validator as v, queryable as q
import published_qe_fields as fields
import published_queryable as qe


def test(case):
    if case.file == v.PLAIN:
        description = case.mode + " is OK"
    else:
        noun = "partialFilterExpression" if case.mode == "createIndexes" else "validator"
        condition = "encrypted field is an error" if case.rejected() else "unencrypted field is OK"
        description = case.mode + " with a " + noun + " on an " + condition
    collection = {"collection": case.coll}
    operations = [{"name": "dropCollection", "object": "db", "arguments": collection}]
    opts = {"validator": case.command()["validator"]} if case.mode == "create" else {}
    operations.append({"name": "createCollection", "object": "db", "arguments": {**collection, **opts}})
    if case.mode != "create":
        if case.file == v.PLAIN:
            key = case.index_model()
            operations.append({"name": "createIndex", "object": "coll",
                               "arguments": {"keys": key["key"], "name": key["name"]}})
        else:
            operations.append({"name": "runCommand", "object": "db",
                               "arguments": {"commandName": case.mode, "command": case.command()}})
    if case.rejected():
        operations[-1]["expectError"] = {"errorContains": v.MESSAGE}
    elif case.mode != "collMod":
        args = {"databaseName": q.DB, "collectionName": case.coll}
        if case.mode == "createIndexes":
            args["indexName"] = case.index_model()["name"]
        operations.append({"name": "assertIndexExists" if "indexName" in args else "assertCollectionExists",
                           "object": "coll" if case.mapped else "testRunner", "arguments": args})
    return {"description": description, "operations": operations}


def projection(name, inputs):
    first = v.Example(name, 0)
    auto = {"keyVaultNamespace": q.vault.DB + "." + q.vault.COLL,
            "kmsProviders": {"local": {"key": inputs[0]["local"]}}, **first.options()}
    entities = [{"client": {"id": "client0", "autoEncryptOpts": auto, "observeEvents": ["commandStartedEvent"]}},
                {"database": {"id": "db", "client": "client0", "databaseName": q.DB}},
                {"collection": {"id": "coll", "database": "db", "collectionName": first.initial}}]
    requirements = fields.requirements(name)
    if name != v.QUERYABLE:
        requirements = [{"minServerVersion": "6.0.0" if name == v.CLASSIC else "4.1.10",
                         "csfle": requirements[0]["csfle"]}]
    return qe.ejson({"description": name, "schemaVersion": "1.25", "runOnRequirements": requirements,
                     "createEntities": entities, "tests": [test(c) for c in v.examples(name)],
                     "initialData": [{"databaseName": q.DB, "collectionName": first.initial, "documents": []}]})


def cases(inputs, root=None):
    for name in v.FILES:
        suite = q.vault.ROOT + name + ".json"
        model = projection(name, inputs)
        if root is not None:
            qe.v.exact(model, json.loads((root / "src/libmongoc/tests/json" / suite).read_bytes()))
        for case, expected in zip(v.examples(name), model["tests"], strict=True):
            item = {"suite": suite, "testIndex": case.index, "model": "qe_validator",
                    "requires": ["automaticQueryAnalysis"], "fileRequirements": model["runOnRequirements"],
                    "createEntities": model["createEntities"], "initialData": model["initialData"], **expected}
            if not case.rejected():
                item.update(explicitHistory="qe-" + case.label, explicitCheck="permittedPredicate")
            else:
                item.update(controlHistory="qe-control-" + case.label,
                            controlOperations=[len(item["operations"]) - 1])
            yield item
