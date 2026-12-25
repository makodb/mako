"""Formalize schema selection and three published binary read cases."""

import hashlib
import json

from mongo80 import classic as c, classic_special as m, qe_validator, queryable as q
import published_classic as base
from published_classic_predicates import BASIC


SHA = "3fc99b85c92004f6272b704e160c86f0e62fa344580b24683cac39e9caf38736"


def vectors(root):
    local = base.read(root, m.LOCAL)
    docs = base.read(root, m.MALFORMED)["initialData"][0]["documents"]
    return {"schemaKey": local["initialData"][0]["documents"][0],
            "schemaValue": local["tests"][0]["outcome"][0]["documents"][0][c.FIELD],
            "malformed": [doc[c.FIELD] for doc in docs]}


def local_entities(uid):
    schema = qe_validator.schema()
    for field in schema["properties"].values():
        rule = field["encrypt"]
        if isinstance(rule["keyId"], list):
            rule["keyId"] = [uid]
    forbidden = {"properties": {"test": {"bsonType": "string"}}, "bsonType": "object", "required": ["test"]}
    for i, spec in enumerate((schema, forbidden)):
        opts = dict(base.automatic(BASIC), schemaMap={q.NAMESPACE: spec})
        yield {"client": {"id": "client" + str(i), "autoEncryptOpts": opts, "observeEvents": ["commandStartedEvent"]}}
    for i, suffix in enumerate(("", "2")):
        db = "encryptedDB" + suffix
        yield {"database": {"id": db, "client": "client" + str(i), "databaseName": q.DB}}
        yield {"collection": {"id": "encryptedColl" + suffix, "database": db, "collectionName": q.COLL}}


def local(x):
    key = x["schemaKey"]
    uid = key["_id"]
    raw = m.row(x["schemaValue"])
    doc = m.row("string0")
    insert = base.operation("insertOne", {"document": doc}, owner="encryptedColl")
    fetch = base.operation("find", {"filter": {"_id": 1}}, owner="encryptedColl", result=[doc])
    lookup = q.lookup([uid])["command"].fields
    vault = lookup.pop("$db")
    events = base.events([lookup, m.metadata(q.COLL, [raw])[1]["command"].fields,
                          {"find": q.COLL, "filter": {"_id": 1}}])
    events[0]["events"][0]["commandStartedEvent"]["databaseName"] = vault
    good = {"description": "A local schema should override", "operations": [insert, fetch],
            "expectEvents": events, "outcome": [base.records([raw])]}
    reject = dict(insert, object="encryptedColl2", expectError={"isError": True, "errorContains": m.INVALID})
    bad = {"description": "A local schema with no encryption is an error", "operations": [reject]}
    return {"description": m.LOCAL, "schemaVersion": "1.23",
            "runOnRequirements": [{"minServerVersion": "4.1.10", "csfle": True}],
            "createEntities": list(local_entities(uid)), "initialData": list(reversed(base.seed(None, [key]))),
            "tests": [good, bad]}


def malformed(x, inputs):
    docs = m.records(x["malformed"])
    opts = dict(base.automatic(BASIC), schemaMap={q.NAMESPACE: qe_validator.schema()})
    tests = []
    for i, (title, error) in enumerate(zip(m.TITLES, m.ERRORS, strict=True)):
        op = base.operation("find", {"filter": {"_id": i + 1}}, error=error, result=None if error else [docs[i]])
        tests.append({"description": title, "operations": [op]})
    return {"description": m.MALFORMED, "schemaVersion": "1.25", "runOnRequirements": base.REQUIREMENTS,
            "createEntities": list(base.entities(opts)), "initialData": base.seed(None, [base.aws_key(inputs)], docs),
            "tests": tests}


def absent():
    entities = list(base.entities(base.automatic(BASIC)))
    entities[-1]["collection"]["collectionName"] = m.COLL
    docs = [{"_id": 1}]
    events = base.events([event["command"].fields for event in m.metadata(m.COLL, docs)])
    initial = dict(base.records([]), collectionName=m.COLL)
    test = {"description": "Insert on an unencrypted collection", "expectEvents": events,
            "operations": [base.operation("insertOne", {"document": docs[0]})],
            "outcome": [dict(initial, documents=docs)]}
    return {"description": m.NONE, "schemaVersion": "1.25", "runOnRequirements": base.REQUIREMENTS,
            "createEntities": entities, "initialData": [initial], "tests": [test]}


def cases(inputs, root=None):
    x = inputs[0]["classicSpecial"]
    if hashlib.sha256(json.dumps(x, sort_keys=True, separators=(",", ":")).encode()).hexdigest() != SHA:
        raise ValueError("changed published schema or read vectors")
    for model in (local(x), malformed(x, inputs), absent()):
        model = base.qe.ejson(model)
        file = model["description"]
        if root is not None:
            base.qe.v.exact(base.read(root, file), model)
        for i in range(len(model["tests"])):
            label = None if file == m.LOCAL and i else m.label(file, i)
            need = ["automaticQueryAnalysis", "aws"]
            item = base.entry(model, i, "classic_schema", need, label, "classicSchema")
            if label is None:
                item.update(controlHistory="qe-control-schema-string", controlOperations=[0])
            yield item
