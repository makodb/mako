"""Check all three published compactions, including succeeded events and key order."""

import hashlib
import json

from mongo80 import qe_compact as c, queryable as q
from published_qe_fields import read, requirements
from published_qe_range import REQUIRES, typed
import published_queryable as qe


DIGEST = "a3d7404e4703e890332986bb086b76a1487fa007566d7c0f8b8f8f44910926a8"


def vectors(root):
    def token(file):
        item = read(root, file)["tests"][0]
        event = item["expectEvents"][0]["events"][-2]["commandStartedEvent"]
        return event["command"]["compactionTokens"]

    return {"equality": token("Compact"), "range": token("Rangev2-Compact")}


def entities(inputs, ranged):
    opts = {"keyVaultNamespace": q.vault.DB + "." + q.vault.COLL, "kmsProviders": {"local": {"key": inputs[0]["local"]}}}
    yield {"client": {"id": "client0", "autoEncryptOpts": opts, "observeEvents": ["commandStartedEvent",
                                                                                 "commandSucceededEvent"]}}
    if not ranged:
        yield {"client": {"id": "client1"}}
    for suffix in ([""] if ranged else ["", "1"]):
        yield {"database": {"id": "db" + suffix, "databaseName": q.DB, "client": "client" + (suffix or "0")}}
        yield {"collection": {"id": "coll" + suffix, "collectionName": q.COLL, "database": "db" + suffix}}


def pair(command):
    name = next(iter(command))
    yield {"commandStartedEvent": {"commandName": name, "command": command}}
    yield {"commandSucceededEvent": {"commandName": name, "reply": {"ok": 1}}}


def test(inputs, case):
    op = {"name": "runCommand", "object": "db", "arguments": {"commandName": c.COMMAND, "command": {c.COMMAND: q.COLL}}}
    if case.mode == c.PLAIN:
        return {"description": "Compact errors on an unencrypted client",
                "operations": [dict(op, object="db1", expectError={"errorContains": c.MISSING})]}
    ops, events = [], []
    events.extend(pair({"listCollections": 1, "filter": {"name": q.COLL}}))
    events.extend(pair(q.lookup([k["_id"] for k in case.keys(inputs)])["command"].fields))
    title = "Compact works"
    command = case.submitted(inputs)
    if case.mode == c.INDEX:
        title += " with 'range' fields"
        doc = {"_id": 0, c.RANGE.path: typed(0)}
        ops.append({"name": "insertOne", "object": "coll", "arguments": {"document": doc}})
        info = q.schema(typed(case.fields))
        doc = {"_id": 0, c.RANGE.path: qe.Kind.ENCRYPTED}
        events.extend(pair({"insert": q.COLL, "ordered": True, "documents": [doc], "encryptionInformation": info}))
        command["encryptionInformation"] = info
    events.extend(pair(command))
    return {"description": title, "operations": [*ops, op], "expectEvents": [{"client": "client0", "events": events}]}


def cases(inputs, root=None):
    encoded = json.dumps(inputs[0]["compaction"], sort_keys=True, separators=(",", ":")).encode()
    if hashlib.sha256(encoded).hexdigest() != DIGEST:
        raise ValueError("unexpected compaction token fixture")
    for file, modes in (("Compact", [c.EQUALITY, c.PLAIN]), ("Rangev2-Compact", [c.INDEX])):
        ranged = modes[0] == c.INDEX
        first = c.Example(modes[0])
        fields = typed(first.fields) if ranged else first.fields
        data = [{"databaseName": q.DB, "collectionName": q.COLL, "documents": [],
                 "createOptions": {"encryptedFields": fields}},
                {"databaseName": q.vault.DB, "collectionName": q.vault.COLL, "documents": first.keys(inputs)}]
        model = qe.ejson({"description": "fle2v2-" + file, "schemaVersion": "1.25",
                          "runOnRequirements": REQUIRES if ranged else requirements(file),
                          "createEntities": list(entities(inputs, ranged)), "initialData": data,
                          "tests": [test(inputs, c.Example(mode)) for mode in modes]})
        if root is not None:
            qe.v.exact(read(root, file), model)
        for i, mode in enumerate(modes):
            yield {"suite": q.vault.ROOT + "fle2v2-" + file + ".json", "testIndex": i, "model": "qe_compact",
                   "requires": ["automaticQueryAnalysis"] if ranged else ["clientSideEncryption"],
                   "fileRequirements": model["runOnRequirements"], "initialData": model["initialData"],
                   "createEntities": model["createEntities"], **model["tests"][i],
                   "explicitHistory": "qe-" + c.Example(mode).name, "explicitCheck": "compaction"}
