"""Audit only selected local-provider cases. Preserve all other KMS gates."""

import base64
import json

from mongo80 import key_vault as v, vault_explicit as model
from mongo80.terms import Bag
import published_vault as vault


FILES = {v.ROOT + k + ".json": k for k in model.TESTS}
NAMED = model.NAMED
EXPLICIT = model.EXPLICIT
CACHE = model.CACHE
PLACEHOLDERS = {"aws": ["accessKeyId", "secretAccessKey"], "azure": ["tenantId", "clientId", "clientSecret"],
                "gcp": ["email", "privateKey"], "kmip": ["endpoint"], "local": ["key"]}


def providers(suffix=""):
    return {k + suffix: {field: {"$$placeholder": 1} for field in fields} for k, fields in PLACEHOLDERS.items()}


def read(root, name):
    return json.loads((root / "src/libmongoc/tests/json" / (v.ROOT + name + ".json")).read_bytes())


def inputs(root):
    cases = read(root, model.CREATE)["tests"]
    extra = {"custom": [cases[i]["operations"][0]["arguments"]["opts"]["keyMaterial"] for i in (9, 10)]}
    for name, provider, i in ((CACHE, "local", 0), (EXPLICIT, model.SECOND, 1)):
        data = read(root, name)
        op = data["tests"][i]["operations"][0]
        vault.exact(op["name"], "decrypt")
        opts = data["createEntities"][1]["clientEncryption"]["clientEncryptionOpts"]
        extra[name] = {"master": opts["kmsProviders"][provider]["key"],
                       "documents": data["initialData"][0]["documents"],
                       "ciphertext": op["arguments"]["value"]}
    return extra


def selected(row):
    return row.get("suite") in FILES and row.get("testIndex") in model.TESTS[FILES[row["suite"]]]


def metadata(name, plan):
    opts = vault.OPTIONS.copy()
    source, = (s.request["providers"] for s in plan.steps if "providers" in s.request)
    label, = source
    if name in (EXPLICIT, CACHE):
        raw = source[label]["key"].data
        opts["kmsProviders"] = {label: {"key": base64.b64encode(raw).decode("ascii")}}
        if name == CACHE:
            opt, = (s.request for s in plan.steps if "keyExpirationMS" in s.request)
            opts["keyExpirationMS"] = opt["keyExpirationMS"]
    else:
        # These files also declare unused remote *placeholders*. Preserve
        # the complete declarations for drift checks and instantiate only
        # the provider selected by this case.
        opts["kmsProviders"] = providers(":name1" if name == NAMED else "")
        vault.exact(label, model.ALT if name == NAMED else "local")
    entities = vault.ENTITIES.copy()
    entities[1] = {"clientEncryption": {"id": vault.ENTITY, "clientEncryptionOpts": opts}}
    docs = [s.request["command"]["documents"] for s in plan.steps if v.SEED in s.rules and s.command == "insert"]
    version = {NAMED: "1.18", EXPLICIT: "1.18", CACHE: "1.22"}.get(name, "1.8")
    return {"schemaVersion": version, "runOnRequirements": vault.GUARD, "createEntities": entities,
            "initialData": [{**vault.NAMESPACE, "documents": vault.ejson(docs[0] if docs else [])}]}


def creation(plan, i):
    events, operations, opts = [], [], {}
    for s in plan.steps:
        api = s.request["api"]
        if api == v.PREFIX + "datakey_opts_set_keyaltnames":
            opts[v.NAMES] = s.request[v.NAMES]
        elif api == v.PREFIX + "datakey_opts_set_keymaterial":
            opts["keyMaterial"] = s.request["keyMaterial"]
        elif api == v.PREFIX + "create_datakey":
            args = {"kmsProvider": s.request["provider"]}
            if opts:
                args["opts"] = opts
            op = {"object": vault.ENTITY, "name": model.CREATE, "arguments": args}
            operations.append(op)
            if i == 10:
                if s.expect.fields != {"success": False, "events": [], "clientEncryptionError": True}:
                    raise ValueError("wrong client error for short key material")
                op["expectError"] = {"isClientError": True}
                continue
            op["expectResult"] = {"$$type": "binData"}
            event, = s.expect.fields["events"]
            command = event["command"].fields
            key, = command["documents"]
            doc = vault.generated_key(False)
            if i in (4, 5):
                doc.update(masterKey=key["masterKey"], status={"$$exists": True})
            elif i == 6:
                if v.NAMES in key:
                    raise ValueError("unexpected empty keyAltNames array")
                doc[v.NAMES] = {"$$exists": False}
            elif i in (7, 8):
                names = key[v.NAMES]
                doc[v.NAMES] = {"$$type": "array"} if isinstance(names, Bag) else names
            events.append({"commandStartedEvent": {"databaseName": event["database"],
                                                   "command": {**command, "documents": [doc]}}})
        elif s.command == "aggregate":
            rows = s.expect.fields["reply"].fields["cursor"].fields["firstBatch"]
            operations.append({"name": "aggregate", "object": "collection0",
                               "arguments": {"pipeline": s.request["command"]["pipeline"]}, "expectResult": rows})
            events.append({"commandStartedEvent": {"commandName": "aggregate"}})
    return {"operations": operations, "expectEvents": [{"client": "client0", "events": events}]}


def explicit(name, plan):
    events, operations, options = [], [], {}
    for s in plan.steps:
        api = s.request["api"]
        if api == model.PAUSE:
            if s.request["usec"] % 1000:
                raise ValueError("wait duration in whole milliseconds")
            operations.append({"object": "testRunner", "name": "wait", "arguments": {"ms": s.request["usec"] // 1000}})
        elif api == v.PREFIX + "encrypt_opts_set_algorithm":
            options["algorithm"] = s.request["algorithm"]
        elif api == v.PREFIX + "encrypt_opts_set_keyaltname":
            options["keyAltName"] = s.request["keyAltName"]
        elif api in (v.PREFIX + "encrypt", v.PREFIX + "decrypt"):
            args = {"value": s.request["value"]}
            if options:
                args["opts"] = options
            operations.append({"object": vault.ENTITY, "name": api.removeprefix(v.PREFIX),
                               "arguments": args, "expectResult": s.expect.fields["value"]})
            if name == CACHE:
                event, = s.expect.fields["events"]
                events.append({"commandStartedEvent": {"command": event["command"].fields}})
    test = {"operations": operations}
    if name == CACHE:
        test["expectEvents"] = [{"client": "client0", "events": events}]
    return test


def checks(name, i):
    if name == EXPLICIT:
        return ["explicitEncryption", "operationResults"]
    if name == CACHE:
        return [*vault.CHECKS, "keyExpiration"]
    if i == 10:
        return ["explicitEncryption", "keyVault", "clientError", "commandStartedEvents"]
    return vault.CHECKS


def audit(plan, data, name, i):
    vault.exact({k: val for k, val in data.items() if k not in ("description", "tests")}, metadata(name, plan))
    test = explicit(name, plan) if name in (EXPLICIT, CACHE) else creation(plan, i)
    vault.exact({k: val for k, val in data["tests"][i].items() if k != "description"}, vault.ejson(test))


def extract(root, rows):
    row, = rows
    for name, indices in model.TESTS.items():
        data = read(root, name)
        for i in indices:
            plan = model.program(row, name, i)
            audit(plan, data, name, i)
            yield {"suite": v.ROOT + name, "testIndex": i, "history": plan.name,
                   "status": "checked", "assertions": checks(name, i)}


def sequence(name, i):
    if name == EXPLICIT:
        return ["encrypt" if i == 0 else "decrypt"]
    if name == CACHE:
        return ["decrypt", "wait", "decrypt"]
    return [model.CREATE, "aggregate"] if i == 8 else [model.CREATE]


def linked(row):
    name, i = FILES[row["suite"]], row["testIndex"]
    if (type(i) is not int or i not in model.TESTS[name] or row.get("gate") != "conditional"
            or row.get("testRequirements") is not None or row.get("ordinary") != []
            or row.get("topologies") != ["load-balanced", "replicaset", "sharded", "single"]
            or row.get("history") != f"vault-{name}-{i}" or row.get("checked") != checks(name, i)):
        raise ValueError("incorrect explicit encryption source")
    vault.exact(row.get("fileRequirements"), vault.GUARD)
    vault.exact(row.get("operations"), sequence(name, i))
    return row["history"]


def disposition(row, site):
    linked(row)
    name, i = FILES[row["suite"]], row["testIndex"]
    prefix = f"/tests/{i}"
    group = prefix + "/expectEvents/0"
    expected = {}
    for pos, op in enumerate(sequence(name, i)):
        path = f"{prefix}/operations/{pos}"
        if op == "wait":
            expected[path] = ("success", op)
        elif i == 10:
            expected[path + "/expectError"] = ("error", op)
        else:
            expected[path + "/expectResult"] = ("result", op)
    if name != EXPLICIT:
        count = 0 if i == 10 else 2 if i == 8 or name == CACHE else 1
        expected[group] = ("eventGroups", "client0")
        for j in range(count):
            expected[f"{group}/events/{j}"] = ("events", "commandStartedEvent")
    kind = site["kind"]
    if (expected.get(site["path"]) != (kind, site["subject"])
            or kind in ("eventGroups", "events") and site.get("channel") != "command"
            or kind == "eventGroups" and (site.get("count") != count or site.get("ignoreExtra") is not False)):
        raise ValueError("unreviewed explicit encryption assertion")
    return "modeled", "explicitEncryption/" + kind
