"""Field-map precedence, existing payloads and the remaining range forms."""

import hashlib
import json

from mongo80 import qe_fields as f, qe_range as r, queryable as q
import published_qe_crud as crud
import published_qe_range as ranges
import published_queryable as qe


VECTOR_SHA256 = "6b340cc33d34edd141e96761204d5d559772bcd4d0e8f360a03afa8ac91473e5"
DEFAULT_RANGE = "Rangev2-Defaults"
WRONG = "Rangev2-WrongType"
LABELS = {f.LOCAL: "encryptedFieldsMap is preferred over remote encryptedFields",
          f.DECRYPT: "FLE2 decrypt of existing data succeeds",
          f.DEFAULTS: "default state collections are applied to encryptionInformation",
          f.PLAIN: "insert with no encryption succeeds"}


def read(root, case):
    source = q.vault.ROOT + "fle2v2-" + case + ".json"
    return json.loads((root / "src/libmongoc/tests/json" / source).read_bytes())


def examples(root):
    doc, vault = read(root, "DecryptExistingData")["initialData"]
    mapped = read(root, "EncryptedFieldsMap-defaults")["tests"][0]["operations"][0]["arguments"]["document"]
    test, = read(root, "Rangev2-Defaults")["tests"]
    stored = test["operations"][-1]["expectResult"]
    expr = test["expectEvents"][0]["events"][-1]["commandStartedEvent"]["command"]["filter"]
    return {"unindexed": doc["documents"][0]["encryptedUnindexed"], "key": vault["documents"][0],
            "mapped": mapped["foo"], "range": {"query": expr["encryptedInt"]["$gt"],
                                                "tags": [r["__safeContent__"] for r in stored]}}


def identifiers(case):
    return ("encryptedDB", "encryptedColl") if case == f.LOCAL else ("db", "coll")


def requirements(case):
    if case == f.LOCAL:
        return qe.REQUIREMENTS
    if case == WRONG:
        return [dict(ranges.REQUIRES[0], maxServerVersion="8.99.99")]
    if case == DEFAULT_RANGE:
        return ranges.REQUIRES
    return [dict(ranges.REQUIRES[0], minServerVersion="7.0.0")]


def projection(case, inputs):
    if case in (WRONG, DEFAULT_RANGE):
        obj = range_projection(case, inputs)
    else:
        obj = field_projection(case, inputs)
    obj.update(description="fle2v2-" + case, runOnRequirements=requirements(case), schemaVersion="1.25")
    return obj


def field_projection(case, inputs):
    plan = f.program(inputs, case)
    db, coll = identifiers(case)
    config = {"keyVaultNamespace": q.vault.DB + "." + q.vault.COLL,
              "kmsProviders": {"local": {"key": inputs[0]["local"]}}}
    if case in (f.LOCAL, f.DEFAULTS):
        config["encryptedFieldsMap"] = f.MAPPED
    entities = [{"client": {"id": "client0", "autoEncryptOpts": config, "observeEvents": ["commandStartedEvent"]}},
                {"database": {"id": db, "client": "client0", "databaseName": q.DB}},
                {"collection": {"id": coll, "database": db, "collectionName": q.COLL}}]
    doc = f.document(inputs, case)
    collection = {"databaseName": q.DB, "collectionName": q.COLL, "documents": [doc] if case == f.DECRYPT else []}
    if f.schema(case) is not None:
        collection["createOptions"] = {"encryptedFields": f.schema(case)}
    seed = [collection]
    if case in (f.LOCAL, f.DECRYPT):
        keys = {"databaseName": q.vault.DB, "collectionName": q.vault.COLL,
                "documents": [inputs[0]["examples"]["key"]]}
        seed.insert(0 if case == f.LOCAL else 1, keys)

    ops, events = [], []
    for s in plan.steps:
        if not s.command or "clientSlot" in s.request:
            continue
        request = s.request
        if "document" in request:
            ops.append({"object": coll, "name": "insertOne", "arguments": {"document": request["document"]}})
        else:
            ops.append({"object": coll, "name": "find", "arguments": {"filter": request["filter"]},
                        "expectResult": s.expect.fields["rows"]})
        for ev in s.expect.fields["events"]:
            if ev["name"] == "listCollections" and ev["database"] == q.vault.DB:
                qe.v.exact(ev["command"].fields, q.vault_metadata()["command"].fields)
                continue
            command = ev["command"].fields
            if case == f.DEFAULTS:
                command = {**command, "encryptionInformation": ranges.typed(q.schema(f.EMPTY))}
            item = {"commandName": ev["name"], "command": command}
            if case == f.LOCAL:
                item["databaseName"] = ev["database"]
            events.append({"commandStartedEvent": item})
    test = {"description": LABELS[case], "operations": ops, "expectEvents": [{"client": "client0", "events": events}]}
    if case != f.DECRYPT:
        test["outcome"] = [{"databaseName": q.DB, "collectionName": q.COLL, "documents": [doc]}]
    return qe.ejson({"createEntities": entities, "initialData": seed, "tests": [test]})


def range_projection(case, inputs):
    domain = f.DefaultRange("Int") if case == DEFAULT_RANGE else r.Domain("Int")
    obj = ranges.projection(domain, inputs)
    obj["createEntities"].extend(crud.projection(r.Domain("Int"), "InsertFind", inputs)["createEntities"][3:])
    if case == WRONG:
        # This test spells trimFactor as int64 and checks a wrong-type
        # find only after a successful insert of the correct BSON type.
        fields = obj["initialData"][0]["createOptions"]["encryptedFields"]
        fields["fields"][0]["queries"]["trimFactor"] = {"$numberLong": "1"}
        insert, find = obj["tests"][-2:]
        find["operations"].insert(0, obj["tests"][0]["operations"][0])
        find["operations"][1]["arguments"]["sort"] = {"_id": 1}
        obj["tests"] = [insert, find]
    else:
        test = crud.operations(domain, "InsertFind", **inputs[0]["examples"]["range"])
        test["description"] = "FLE2 Range applies defaults for trimFactor and sparsity"
        test["operations"][-1]["expectResult"][1]["_id"] = ranges.typed(1)
        obj["tests"] = [test]
    return obj


def cases(inputs, root=None):
    raw = json.dumps(inputs[0]["examples"], sort_keys=True, separators=(",", ":")).encode()
    if hashlib.sha256(raw).hexdigest() != VECTOR_SHA256:
        raise ValueError("field input vectors disagree with the published suite")
    for case in (*f.CASES, DEFAULT_RANGE, WRONG):
        model = projection(case, inputs)
        if root is not None:
            qe.v.exact(model, read(root, case))
        for i, test in enumerate(model["tests"]):
            item = {"suite": q.vault.ROOT + "fle2v2-" + case + ".json", "testIndex": i,
                    "model": "qe_fields", "requires": ["automaticQueryAnalysis"],
                    "fileRequirements": model["runOnRequirements"], "localFixture": "qe_inputs",
                    "createEntities": model["createEntities"], "initialData": model["initialData"], **test}
            if case != WRONG:
                item["explicitHistory"] = "qe-range-defaults" if case == DEFAULT_RANGE else "qe-field-" + case.lower()
                item["explicitCheck"] = "storedTags" if case == DEFAULT_RANGE else "fieldSelection"
            yield item
