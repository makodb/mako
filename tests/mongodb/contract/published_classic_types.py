"""Project the 18 automatic type examples without using a live response."""

import hashlib
import json

from mongo80 import classic as c, classic_types as t, queryable as q
import published_classic as base
import published_explicit as explicit


TYPES = "types"
DIGEST = "1e8f45b83a8c430a5ec8d96595cddfa1f8a7a091f02f1b643b5d60b30282ae25"


def vectors(root):
    tests = base.read(root, TYPES)["tests"]
    return {name: tests[i]["outcome"][0]["documents"][0]["encrypted_" + name]
            for i, name in enumerate(t.PUBLIC) if not t.reason(name, False)}


def ejson(name):
    value = t.PUBLIC[name]
    if name == "objectId":
        return {"$oid": value.data.hex().upper()}
    if name in ("int", "double", "decimal"):
        number = t.decimal128.render(value) if name == "decimal" else str(value)
        return {"$number" + name.title(): number}
    if name == "symbol":
        return {"$symbol": value.text}
    if name == "timestamp":
        return {"$timestamp": {"t": value.value >> 32, "i": value.value % 2**32}}
    if name == "regex":
        return {"$regularExpression": {"pattern": value.pattern, "options": value.options}}
    if name == "undefined":
        return {"$undefined": True}
    if name.startswith("javascript"):
        scope = {} if value.scope is None else {"$scope": value.scope}
        return {"$code": value.text, **scope}
    if name in ("minKey", "maxKey"):
        return {"$" + name: 1}
    # The 2.6.1 source supplies true under the field declared as null.
    if name == "null":
        return True
    return base.qe.ejson(value)


def entities(index, schema):
    config = base.automatic({"aws": explicit.providers()["aws"]})
    config["schemaMap"] = {q.NAMESPACE: schema}
    client, db, coll = list(base.entities(config))
    client["client"]["id"] = "client" + str(index)
    db["database"].update(client="client" + str(index), id="db" + str(index))
    coll["collection"].update(database="db" + str(index), id="coll" + str(index))
    return [client, db, coll]


def projection(inputs):
    fixed = inputs[0]["classicTypes"]
    raw = json.dumps(fixed, sort_keys=True, separators=(",", ":")).encode()
    if hashlib.sha256(raw).hexdigest() != DIGEST:
        raise ValueError("unexpected type example ciphertext")
    key = base.aws_key(inputs)
    entities_list, tests = [], []
    for i, name in enumerate(t.PUBLIC):
        field = "encrypted_" + name
        schema = {"bsonType": "object", "properties": {field: c.property_rule(c.DEFAULT_ID, bson=name)}}
        entities_list.extend(entities(i, schema))
        row = {"_id": 1, field: ejson(name)}
        error = None
        if t.reason(name, False):
            error = ("Cannot encrypt " if name in t.NEVER else "") + "element of type: " + name
        owner = "coll" + str(i)
        ops = [base.operation("insertOne", {"document": row}, owner=owner, error=error)]
        test = {"description": "type=" + name, "operations": ops}
        if not error:
            ops.append(base.operation("find", {"filter": {"_id": 1}}, owner=owner, result=[row]))
            stored = {"_id": 1, field: fixed[name]}
            test["outcome"] = [base.records([stored])]
            commands = [q.lookup([c.DEFAULT_ID])["command"].fields,
                        {"insert": q.COLL, "ordered": True, "documents": [stored]},
                        {"find": q.COLL, "filter": {"_id": 1}}]
            test["expectEvents"] = base.events(commands, "client" + str(i))
        tests.append(test)
    return base.qe.ejson({"description": TYPES, "schemaVersion": "1.25", "runOnRequirements": base.REQUIREMENTS,
                          "createEntities": entities_list, "initialData": base.seed(None, [key]), "tests": tests})


def cases(inputs, root=None):
    model = projection(inputs)
    if root is not None:
        base.qe.v.exact(base.read(root, TYPES), model)
    for i, name in enumerate(t.PUBLIC):
        item = base.entry(model, i, "classic_types", ["automaticQueryAnalysis", "aws"])
        if name != "null":
            item.update(explicitHistory="qe-" + t.label(False), explicitCheck="type", valueType=name)
        else:
            item.update(sourceDiscrepancy="declared-null-input-boolean",
                        controlHistory="qe-control-schema-boolean", controlOperations=[0])
        yield item
