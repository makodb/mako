"""Reconstruct the published equality tests from the state model."""

import hashlib
import json

from mongo80 import qe_crud as crud, qe_equality as e, qe_fields as f, queryable as q
import published_qe_fields as fields
import published_queryable as qe


DIGEST = "c13cdec82f735b6789557d842a5176abe599a7cbaa610572878f6ac4b9c91be9"
TITLES = {e.INDEXED: ("Insert and find FLE2 indexed field",),
          e.ALIAS: ("Insert and find FLE2 indexed field", "Create translates keyAltName"),
          e.UNINDEXED: ("Insert and find FLE2 unindexed field", "Query with an unindexed field fails"),
          e.VALIDATOR: ("encryptedFields is preferred over jsonSchema",),
          e.FIND_MODIFY: ("findOneAndUpdate can query an FLE2 indexed field",
                          "findOneAndUpdate can modify an FLE2 indexed field"),
          e.UPDATE: ("Update can query an FLE2 indexed field", "Update can modify an FLE2 indexed field"),
          e.DELETE: ("Delete can query an FLE2 indexed field",),
          e.MISSING: ("FLE2 encrypt fails with missing key", "FLE2 decrypt fails with missing key"),
          e.INT: ("insert, replace, and find with queryable encryption",)}


def read(root, name):
    return json.loads((root / "src/libmongoc/tests/json" / name).read_bytes())


def vectors(root):
    def source(file):
        return read(root, q.vault.ROOT + "fle2v2-" + file + ".json")["tests"]

    indexed, = source("InsertFind-Indexed")
    write, modify = source("Update")
    integer, = read(root, "unified/poc-queryable-encryption.json")["tests"]
    first = indexed["expectEvents"][0]["events"][-1]["commandStartedEvent"]["command"]["filter"]
    second = write["expectEvents"][0]["events"][-1]["commandStartedEvent"]["command"]["updates"][0]["q"]
    tags = {value: test["operations"][-1]["expectResult"][0][q.SAFE][0]
            for value, test in (("123", indexed), ("value123", write), ("value456", modify), ("22", integer))}
    return {"queries": {"123": first[q.INDEXED]["$eq"], "value123": second[q.INDEXED]["$eq"]}, "tags": tags}


def requirements(file):
    if file == e.INT:
        return [{"minServerVersion": "7.0", "csfle": True, "topologies": ["replicaset", "load-balanced", "sharded"]}]
    req = fields.requirements(file)
    if file == e.ALIAS:
        return [dict(req[0], csfle={"minLibmongocryptVersion": "1.18.0"})]
    return req


def entities(case, inputs):
    auto = {"keyVaultNamespace": q.vault.DB + "." + q.vault.COLL, "kmsProviders": {"local": {"key": inputs[0]["local"]}}}
    if case.file == e.ALIAS:
        field, = case.fields["fields"]
        source = {k: v for k, v in field.items() if k != "keyId"}
        auto["encryptedFieldsMap"] = {q.NAMESPACE: {"fields": [{**source, "keyAltName": "altname"}]}}
    for plain in (False, True):
        if plain and case.file in (e.DELETE, e.MISSING):
            continue
        if case.file == e.INT:
            name = "unencrypted" if plain else "encrypted"
            client = {"id": "client" + str(int(plain))}
            db, coll, database, collection = name + "DB", name + "Coll", e.INT, "encrypted"
        else:
            suffix = "_unencrypted" if plain else ""
            client = {"id": "client_unencrypted" if plain else "client0"}
            db, coll, database, collection = "db" + suffix, "coll" + suffix, q.DB, q.COLL
            if not plain or case.file != e.UPDATE:
                client["observeEvents"] = ["commandStartedEvent"]
        if not plain:
            client["autoEncryptOpts"] = auto
        yield {"client": client}
        yield {"database": {"id": db, "client": client["id"], "databaseName": database}}
        yield {"collection": {"id": coll, "database": db, "collectionName": collection}}


def seed(case, inputs):
    keys = {"databaseName": q.vault.DB, "collectionName": q.vault.COLL, "documents": case.keys(inputs)}
    opts = {"encryptedFields": case.fields}
    if case.file == e.VALIDATOR:
        opts["validator"] = e.VALIDATION
    docs = [{f.UNINDEXED: inputs[0]["examples"]["unindexed"]}] if case.file == e.MISSING else []
    collection = {"databaseName": q.DB, "collectionName": q.COLL, "createOptions": opts, "documents": docs}
    if case.file == e.INT:
        return [keys, dict(collection, databaseName=e.INT, collectionName="encrypted")]
    return [collection, keys]


def events(cmds):
    return [{"client": "client0", "events": [{"commandStartedEvent": {"commandName": next(iter(c)), "command": c}}
                                               for c in cmds]}]


def expected(case, inputs):
    name = case.file
    plain, app = ("unencryptedColl", "encryptedColl") if name == e.INT else ("coll_unencrypted", "coll")
    ops = []
    test = {"description": TITLES[name][case.index], "operations": ops}

    def add(op, args, expected=None, *, owner=app, error=None):
        operation = {"name": op, "arguments": args, "object": owner}
        if error is not None:
            operation["expectError"] = {"errorContains": error}
        if expected is not None:
            operation["expectResult"] = expected
        ops.append(operation)

    key = case.lookup()["command"].fields
    if name == e.ALIAS and case.index:
        for method in ("dropCollection", "createCollection"):
            add(method, {"collection": q.COLL}, owner="db")
        cmds = [{"drop": n} for n in (*q.state().values(), q.COLL)]
        create = [ev["command"].fields for ev in q.create(case.fields).expect.fields["events"]]
        test["expectEvents"] = events([*cmds, *create[:2], key, *create[2:]])
        return test
    if name == e.MISSING:
        if case.index:
            add("find", {"filter": {}}, error=e.NO_KEYS)
        else:
            add("insertOne", {"document": case.before()}, error=e.NO_KEYS)
        return test

    add("insertOne", {"document": case.before()})
    query = {case.path: case.original}
    if name == e.UNINDEXED and case.index:
        add("find", {"filter": query}, error="encrypt")
        return test
    if name == e.INT:
        add("replaceOne", {"filter": query, "replacement": {case.path: 22}})
        add("find", {"filter": {case.path: 22}}, case.after())
    elif name == e.DELETE:
        add("deleteOne", {"filter": query}, {"deletedCount": 1})
        test["outcome"] = [{"databaseName": q.DB, "collectionName": q.COLL, "documents": []}]
    elif name in (e.FIND_MODIFY, e.UPDATE):
        update = {"$set": {case.path: "value456"} if case.changed else {"foo": "bar"}}
        args = {"filter": query, "update": update}
        if name == e.FIND_MODIFY:
            add("findOneAndUpdate", dict(args, returnDocument="Before"), case.before())
        else:
            add("updateOne", args, {"matchedCount": 1, "modifiedCount": 1, "upsertedCount": 0})
        if case.changed:
            add("find", {"filter": {"_id": 1}}, [{case.path: "value456"}])
    else:
        add("find", {"filter": {"_id": 1} if name == e.UNINDEXED else query}, case.after())
    if name != e.DELETE:
        add("find", {"filter": {}}, case.raw(inputs), owner=plain)
    if name == e.INT:
        return test
    additional = {} if name == e.UNINDEXED else {"encryptionInformation": q.schema(case.fields)}
    commands = [] if name == e.ALIAS else [{"listCollections": 1, "filter": {"name": q.COLL}}]
    commands.extend([key, {"insert": q.COLL, "ordered": True, **additional,
                            "documents": [{"_id": 1, case.path: qe.Kind.ENCRYPTED}]}])
    if name == e.UNINDEXED:
        predicate = {"_id": {"$eq": 1}}
    else:
        value = e.fixture(inputs)["queries"][case.original]
        predicate = {case.path: {"$eq": value}}
    change = {"$set": {case.path: qe.Kind.ENCRYPTED} if case.changed else {"foo": "bar"}}
    cmd = crud.command(name if name in e.WRITES else "InsertFind", predicate, change)
    cmd.pop("$db", None)
    commands.append({**cmd, **additional})
    if case.changed:
        commands.append({"find": q.COLL, "filter": {"_id": {"$eq": 1}}})
    test["expectEvents"] = events(commands)
    return test


def projection(file, inputs):
    first = e.Case(file)
    return qe.ejson({"description": file if file == e.INT else "fle2v2-" + file,
                     "schemaVersion": "1.23" if file == e.INT else "1.25", "runOnRequirements": requirements(file),
                     "createEntities": list(entities(first, inputs)), "initialData": seed(first, inputs),
                     "tests": [expected(case, inputs) for case in e.cases() if case.file == file]})


def cases(inputs, root=None):
    raw = json.dumps(inputs[0]["equality"], sort_keys=True, separators=(",", ":")).encode()
    if hashlib.sha256(raw).hexdigest() != DIGEST:
        raise ValueError("unexpected public equality vector")
    for file in e.FILES:
        model = projection(file, inputs)
        if root is not None:
            qe.v.exact(read(root, e.Case(file).source), model)
        for i, test in enumerate(model["tests"]):
            case = e.Case(file, i)
            item = {"suite": case.source, "testIndex": i, "model": "qe_equality",
                    "requires": ["automaticQueryAnalysis"], "fileRequirements": model["runOnRequirements"],
                    "createEntities": model["createEntities"], "initialData": model["initialData"], **test}
            if not (file == e.UNINDEXED and i):
                item.update(explicitHistory="qe-" + case.label, explicitCheck="equality")
            else:
                item.update(controlHistory="qe-control-unindexed", controlOperations=[1])
            yield item
