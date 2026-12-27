"""Check automatic range CRUD tests against the field model and public vectors."""

import hashlib
import json

from mongo80 import qe_crud as crud, qe_range as r, queryable as q
import published_qe_range as ranges
import published_queryable as qe


VECTOR_SHA256 = "6af997787572031c68f29ecad0c10600ccae92a079fc09286bf9f414fbe868b2"
NAMES = {"InsertFind": "find", "Aggregate": "aggregate", "Update": "updateOne",
         "FindOneAndUpdate": "findOneAndUpdate", "Delete": "deleteOne"}
BIN = {"$$type": "binData"}


def read(root, domain, action):
    file = domain.source.removesuffix("Correctness.json") + action + ".json"
    return json.loads((root / "src/libmongoc/tests/json" / file).read_bytes())


def vectors(root):
    """The public interop examples agree on the same query and stored tag vectors."""
    result = {}
    for domain in map(r.Domain, r.TYPES):
        initial, = read(root, domain, "InsertFind")["tests"]
        updated, = read(root, domain, "Update")["tests"]
        command = initial["expectEvents"][0]["events"][-1]["commandStartedEvent"]["command"]
        zero, one = initial["operations"][-1]["expectResult"]
        _, two = updated["operations"][-1]["expectResult"]
        result[domain.name] = {"query": command["filter"][domain.path]["$gt"],
                               "tags": [doc[q.SAFE] for doc in (zero, one, two)]}
    verify(result)
    return result


def verify(vectors):
    raw = json.dumps(vectors, sort_keys=True, separators=(",", ":")).encode()
    if hashlib.sha256(raw).hexdigest() != VECTOR_SHA256:
        raise ValueError("range vector differs from pinned examples")


def operations(domain, action, query, tags):
    field = domain.path
    result, state = crud.effects(domain, action)
    def scalar(value):
        return {"$numberDouble": str(int(value))} if type(value) is float else ranges.typed(value)

    predicate = {field: {"$gt": scalar(domain.value(0))}}

    def typed(row):
        return {"_id": row["_id"], field: scalar(row[field])}

    def op(name, args):
        return {"name": name, "object": "coll", "arguments": args}

    body = [op("insertOne", {"document": typed(domain.doc(i))}) for i in (0, 1)]
    args = {"pipeline": [{"$match": predicate}]} if action == "Aggregate" else {"filter": predicate}
    if action in ("Update", "FindOneAndUpdate"):
        args["update"] = {"$set": {field: scalar(domain.value(2))}}
    if action == "FindOneAndUpdate":
        args["returnDocument"] = "Before"
        result = typed(result)
    elif type(result) is list:
        result = [typed(row) for row in result]
    body.append({**op(NAMES[action], args), "expectResult": result})
    # Both source spellings decode to BSON int32.
    canonical_id = domain.name == "Decimal" or (domain.name == "DecimalPrecision" and action in
                                               ("Aggregate", "Delete", "FindOneAndUpdate"))
    body.append({**op("find", {"filter": {}}), "object": "coll_unencrypted",
                 "expectResult": [{"_id": ranges.typed(i) if canonical_id else i, field: BIN, q.SAFE: tags[n]}
                                  for i, n in state.items()]})

    schema = q.schema(ranges.typed(domain.fields()))
    events = [{"listCollections": 1, "filter": {"name": q.COLL}}, qe.ejson(q.lookup([q.FIRST])["command"].fields)]
    events.extend({"insert": q.COLL, "documents": [{"_id": i, field: BIN}], "ordered": True,
                   "encryptionInformation": schema} for i in (0, 1))
    observed = crud.command(action, {field: {"$gt": query}}, {"$set": {field: BIN}})
    events.append({**observed, "encryptionInformation": schema})
    items = [{"commandStartedEvent": {"command": event, "commandName": next(iter(event))}} for event in events]
    title = "Insert and Find" if action == "InsertFind" else action
    return {"description": f"FLE2 Range {domain.name}. {title}.", "operations": body,
            "expectEvents": [{"client": "client0", "events": items}]}


def projection(domain, action, inputs):
    doc = ranges.projection(domain, inputs)
    doc["description"] = doc["description"].removesuffix("Correctness") + action
    doc["createEntities"].extend([{"client": {"id": "client_unencrypted"}},
                                  {"database": {"id": "db_unencrypted", "client": "client_unencrypted",
                                                "databaseName": q.DB}},
                                  {"collection": {"id": "coll_unencrypted", "database": "db_unencrypted",
                                                  "collectionName": q.COLL}}])
    if domain.name == "Date" and action == "Aggregate":
        doc["createEntities"][3]["client"]["observeEvents"] = ["commandStartedEvent"]
    doc["tests"] = [operations(domain, action, **inputs[0]["rangeVectors"][domain.name])]
    return doc


def cases(inputs, root=None):
    verify(inputs[0]["rangeVectors"])
    for domain in map(r.WholeValues, r.TYPES):
        crud.fixture(inputs, domain)
        for action in crud.ACTIONS:
            source = domain.source.removesuffix("Correctness.json") + action + ".json"
            if root is not None:
                qe.v.exact(read(root, domain, action), projection(domain, action, inputs))
            # Reference the pinned values once, by domain and plaintext position.
            table = "rangeVectors." + domain.name
            test = operations(domain, action, {"$$qeInput": table + ".query"},
                              [{"$$qeInput": table + f".tags.{i}"} for i in range(3)])
            yield {"suite": source, "testIndex": 0, "model": "qe_crud", "requires": ["automaticQueryAnalysis"],
                   "fileRequirements": ranges.requirements(domain), "localFixture": "qe_inputs",
                   "encryptedFields": ranges.typed(domain.fields()), **test,
                   "explicitHistory": "qe-" + crud.name(domain, action), "explicitCheck": "storedTags"}
