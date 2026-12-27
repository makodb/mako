"""Public KMS contracts. Credentials remain placeholders and no provider is contacted."""

import hashlib
import json

from mongo80 import classic as c, provider_lookup, qe_validator, queryable as q
import published_classic as base


ACCESS = "accessToken-"
TEMPORARY = "awsTemporary"
CLOUDS = ("azure", "gcp")
PROVIDERS = (*CLOUDS, "kmip")
NAMES = {"azure": "Azure", "gcp": "GCP", "kmip": "KMIP", "kmip_delegated": "KMIP delegated"}
DELEGATED = "kmip_delegated"
FIELD = c.FIELD + "_"
PLACEHOLDER = {"$$placeholder": 1}


def vectors(root):
    keys, values, stamps = {}, {}, {}
    for provider in PROVIDERS:
        data = base.read(root, provider + "KMS")
        for i, key in enumerate(data["initialData"][1]["documents"]):
            name = DELEGATED if i else provider
            keys[name] = key
            values[name] = data["tests"][i]["outcome"][0]["documents"][0][FIELD + name]
        if provider in CLOUDS:
            special = base.read(root, ACCESS + provider)["initialData"][1]["documents"][0]
            stamps[provider] = {field: special[field] for field in ("creationDate", "updateDate")}
    props = data["initialData"][0]["createOptions"]["validator"]["$jsonSchema"]["properties"]
    others = {p: props[FIELD + p]["encrypt"]["keyId"][0] for p in ("aws", "local")}
    return {"keys": keys, "values": values, "timestamps": stamps, "additionalIds": others}

SHA = "930ee27fea4624e9f6489fea1b991ae083d6c1e56ee4d3fdf37021a35d29e6d6"


def access(x, provider):
    key = dict(x["keys"][provider], keyAltNames=["my-key"], **x["timestamps"][provider])
    options = base.automatic({provider: {"accessToken": PLACEHOLDER}})
    entities = [{"client": {"id": "client", "autoEncryptOpts": options}},
                {"database": {"id": "db", "client": "client", "databaseName": "db"}},
                {"collection": {"id": "coll", "database": "db", "collectionName": "coll"}},
                {"clientEncryption": {"id": "clientEncryption",
                                      "clientEncryptionOpts": dict(options, keyVaultClient="client")}}]
    schema = {"bsonType": "object", "properties": {"secret": c.property_rule(key["_id"])}}
    initial = base.seed(schema, [key])
    namespace = {"databaseName": "db", "collectionName": "coll"}
    initial[0].update(namespace)
    action = base.operation("insertOne", {"document": {"_id": 1, "secret": "string0"}})
    value = x["values"][provider]
    msg = " encrypt using access token " + NAMES[provider] + " credentials"
    auto = {"description": "Auto" + msg, "operations": [action],
            "outcome": [{**namespace, "documents": [{"_id": 1, "secret": value}]}]}
    opts = {"keyAltName": "my-key", "algorithm": c.DETERMINISTIC}
    encrypt = base.operation("encrypt", {"value": "string0", "opts": opts}, owner="clientEncryption", result=value)
    explicit = {"description": "Explicit" + msg, "operations": [encrypt]}
    requirements = [{"minServerVersion": "4.1.10", "csfle": {"minLibmongocryptVersion": "1.6.0"}}]
    return {"description": ACCESS + provider, "schemaVersion": "1.28", "runOnRequirements": requirements,
            "createEntities": entities, "initialData": initial, "tests": [auto, explicit]}


def insert(field, uid, value, message):
    raw = {"_id": 1, field: value}
    action = base.operation("insertOne", {"document": {"_id": 1, field: "string0"}})
    find = q.lookup([uid])["command"].fields
    find.pop("readConcern")
    write = {"insert": q.COLL, "documents": [raw], "ordered": True}
    return {"description": "Insert a document with auto encryption using " + message, "operations": [action],
            "outcome": [base.records([raw])], "expectEvents": base.events([c.metadata()["command"].fields, find, write])}


def temporary(inputs):
    key = base.aws_key(inputs)
    aws = base.explicit.providers()["aws"]
    entities = []
    for i, token in enumerate((PLACEHOLDER, "bad")):
        options = base.automatic({"aws": dict(aws, sessionToken=token)})
        client, db, coll = base.entities(options)
        if i:
            client["client"].update(id="client1")
            db["database"].update(id="db1", client="client1")
            coll["collection"].update(id="coll1", database="db1")
        entities.extend([client, db, coll])
    value = inputs[0]["classicAWS"]["equal"][0]
    success = insert(c.FIELD, key["_id"], value, "the AWS provider with temporary credentials")
    args = success["operations"][0]["arguments"]
    failure = base.operation("insertOne", args, owner="coll1", error="security token")
    return {"description": TEMPORARY, "schemaVersion": "1.25", "runOnRequirements": base.REQUIREMENTS,
            "createEntities": entities, "initialData": base.seed(qe_validator.schema(), [key]),
            "tests": [success, {"description": "Insert with invalid temporary credentials", "operations": [failure]}]}


def kms(x, provider):
    opts = base.automatic({provider: base.explicit.providers()[provider]})
    ids = {**x["additionalIds"], **{name: key["_id"] for name, key in x["keys"].items()}}
    schema = {"bsonType": "object", "properties": {FIELD + k: c.property_rule(uid) for k, uid in ids.items()}}
    names = (provider, DELEGATED) if provider == "kmip" else (provider,)
    tests = [insert(FIELD + name, ids[name], x["values"][name], NAMES[name] + " KMS provider") for name in names]
    keys = [x["keys"][name] for name in names]
    return {"description": provider + "KMS", "schemaVersion": "1.25", "runOnRequirements": base.REQUIREMENTS,
            "createEntities": list(base.entities(opts)), "initialData": base.seed(schema, keys), "tests": tests}


def models(inputs):
    x = inputs[0]["classicProviders"]
    if hashlib.sha256(json.dumps(x, sort_keys=True, separators=(",", ":")).encode()).hexdigest() != SHA:
        raise ValueError("changed public provider vectors")
    for provider in CLOUDS:
        yield access(x, provider), provider
    yield temporary(inputs), "aws"
    for provider in PROVIDERS:
        yield kms(x, provider), provider


def cases(inputs, root=None):
    for model, provider in models(inputs):
        model = base.qe.ejson(model)
        if root is not None:
            base.qe.v.exact(base.read(root, model["description"]), model)
        for i, test in enumerate(model["tests"]):
            explicit = test["operations"][0]["name"] == "encrypt"
            need = [provider] if explicit else ["automaticQueryAnalysis", provider]
            selection = provider_lookup.Selection(model["description"], i)
            base.qe.v.exact(selection.provider, provider)
            base.qe.v.exact(selection.alias, explicit)
            docs = model["initialData"][1]["documents"]
            if q.vault.decoded(docs) != selection.documents(inputs[0]):
                raise ValueError("changed provider lookup input")
            yield base.entry(model, i, "classic_provider", need, selection.label, "providerLookup")
