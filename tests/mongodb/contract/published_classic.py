"""Classic encrypted string insertion with a local or named test provider."""

from base64 import b64encode
import hashlib
import json

from mongo80 import classic as c, queryable as q
import published_explicit as explicit
import published_queryable as qe


REQUIREMENTS = [{"minServerVersion": "4.1.10", "csfle": {"minLibmongocryptVersion": "1.15.1"}}]
LOCAL_SHA = "89a6b86c171e8f79c601e2ae7fd5ea46e3e84e6462b0ee6ae00628915805208c"
BINARY = {"$$type": "binData"}
TITLES = {c.NAMED: "Automatically encrypt and decrypt with a named KMS provider",
          c.LOCAL: "Insert a document with auto encryption using local KMS provider"}


def read(root, file):
    return explicit.read(root, file)


def vectors(root):
    local = read(root, c.LOCAL)
    named = read(root, c.NAMED)
    nkey = explicit.read(root, c.x.EXPLICIT)["tests"][1]["operations"][0]["arguments"]["value"]
    version = named["createEntities"][0]["client"]["autoEncryptOpts"]["kmsProviders"][c.x.SECOND]
    value = local["tests"][0]["operations"][1]["expectResult"][0][c.FIELD]
    other = named["tests"][0]["outcome"][0]["documents"][0][c.FIELD]
    return {"local": {"key": local["initialData"][1]["documents"][0], "expected": value},
            "named": {"key": named["initialData"][1]["documents"][0], "expected": other, "master": version["key"],
                      "additional": nkey}}


def automatic(providers):
    return {"keyVaultNamespace": q.vault.DB + "." + q.vault.COLL, "kmsProviders": providers}


def entities(opts, *, plain=False, observe_plain=False, observe=True):
    for raw in ([False, True] if plain else [False]):
        suffix = "_unencrypted" if raw else ""
        client = {"id": "client_unencrypted" if raw else "client0"}
        if not raw:
            client["autoEncryptOpts"] = opts
        if (observe_plain if raw else observe):
            client["observeEvents"] = ["commandStartedEvent"]
        yield {"client": client}
        yield {"database": {"id": "db" + suffix, "client": client["id"], "databaseName": q.DB}}
        yield {"collection": {"id": "coll" + suffix, "database": "db" + suffix, "collectionName": q.COLL}}


def records(docs):
    return {"databaseName": q.DB, "collectionName": q.COLL, "documents": docs}


def seed(schema, keys, docs=None):
    initial = records(docs or [])
    if schema is not None:
        initial["createOptions"] = {"validator": {"$jsonSchema": schema}}
    return [initial, {**qe.v.NAMESPACE, "documents": keys}]


def events(commands, client="client0"):
    return [{"client": client, "events": [{"commandStartedEvent": {"commandName": next(iter(cmd)), "command": cmd}}
                                          for cmd in commands]}]


def operation(name, args, *, owner="coll", result=None, error=None):
    op = {"object": owner, "name": name, "arguments": args}
    if result is not None:
        op["expectResult"] = result
    if error is not None:
        op["expectError"] = {"errorContains": error}
    return op


def source(case, inputs):
    key, master, value = case.fixtures(inputs)
    uid = key["_id"]
    providers = {case.provider: {"key": b64encode(master.data).decode()}}
    header = {"description": case.file, "schemaVersion": "1.25", "runOnRequirements": REQUIREMENTS,
              "initialData": seed(case.schema(uid), [key])}
    if not case.named:
        providers["aws"] = explicit.providers()["aws"]
    header["createEntities"] = list(entities(automatic(providers), plain=not case.named))
    test = {"description": TITLES[case.file]}
    raw = case.raw(value, BINARY)
    operations = [operation("insertOne", {"document": case.document()})]
    find = q.lookup([uid])["command"].fields
    if not case.named:
        find.pop("readConcern")
    commands = [c.metadata()["command"].fields, find, {"insert": q.COLL, "documents": [raw], "ordered": True}]
    if case.named:
        operations.append(operation("find", {"filter": {"_id": 1}}, result=[case.document()]))
        commands.append({"find": q.COLL, "filter": {"_id": 1}})
        test["outcome"] = [records([raw])]
    else:
        operations.append(operation("find", {"filter": {}}, owner="coll_unencrypted", result=[raw]))
    test.update(operations=operations, expectEvents=events(commands))
    return qe.ejson({**header, "tests": [test]})


def entry(model, i, name, requires, label=None, check=None):
    result = {"suite": q.vault.ROOT + model["description"] + ".json", "testIndex": i, "model": name,
              "fileRequirements": model["runOnRequirements"], "requires": requires,
              "createEntities": model["createEntities"], "initialData": model["initialData"], **model["tests"][i]}
    if label:
        result.update(explicitHistory="qe-" + label, explicitCheck=check)
    return result


def cases(inputs, root=None):
    serialized = json.dumps(inputs[0]["classic"], sort_keys=True, separators=(",", ":")).encode()
    if hashlib.sha256(serialized).hexdigest() != LOCAL_SHA:
        raise ValueError("changed public local encryption vectors")
    for file in (c.LOCAL, c.NAMED):
        case = c.Provider(file)
        model = source(case, inputs)
        if root is not None:
            qe.v.exact(read(root, file), model)
        yield entry(model, 0, "classic_local", ["automaticQueryAnalysis", case.provider], case.label, "classicLocal")


AWS_SHA = "99631d4a95492924b5ee4aa376f8b3d9295d7932375f8681240685c96fea32e2"


def fixtures(root):
    base = read(root, "basic")
    eq = read(root, "getMore")["initialData"][0]["documents"]
    rand = read(root, "find")["initialData"][0]["documents"][1]["random"]
    return {"key": base["initialData"][1]["documents"][0],
            "equal": [doc[c.FIELD] for doc in eq], "random": rand}


def aws_key(inputs):
    literal = inputs[0]["classicAWS"]
    raw = json.dumps(literal, sort_keys=True, separators=(",", ":")).encode()
    if hashlib.sha256(raw).hexdigest() != AWS_SHA:
        raise ValueError("changed public AWS encryption vectors")
    key = literal["key"]
    if q.vault.decoded(key["_id"]) != c.DEFAULT_ID or key["masterKey"]["provider"] != "aws":
        raise ValueError("wrong public provider or example key")
    return key
