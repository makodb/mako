"""Cross-check key vault inputs, preimages, outcomes and C command events."""

import base64
import json
import re

from mongo80 import key_vault as vault
from mongo80.terms import Binary, Millis, Number

FILES = {vault.ROOT + name + ".json": name for name in vault.KEYS}
GUARD = [{"csfle": True}]
CHECKS = ["explicitEncryption", "keyVault", "operationResults", "commandStartedEvents"]
ENTITY = "clientEncryption0"
NAMESPACE = {"databaseName": vault.DB, "collectionName": vault.COLL}
CLIENT = {"id": "client0", "observeEvents": ["commandStartedEvent"]}
OPTIONS = {"keyVaultClient": "client0", "keyVaultNamespace": "keyvault.datakeys",
           "kmsProviders": {"local": {"key": {"$$placeholder": 1}}}}
ENTITIES = [{"client": CLIENT}, {"clientEncryption": {"id": ENTITY, "clientEncryptionOpts": OPTIONS}},
            {"database": {"id": "database0", "client": "client0", "databaseName": vault.DB}},
            {"collection": {"id": "collection0", "database": "database0", "collectionName": vault.COLL}}]


def exact(left, right):
    if json.dumps(left, sort_keys=True) != json.dumps(right, sort_keys=True):
        raise ValueError("changed key vault source")


def inputs(root):
    # Only declared inputs, never an expected result or live observation.
    lib = root / "src/libmongoc/tests"
    driver = (lib / "unified/entity-map.c").read_text()
    literal, = re.findall(r'const char local_masterkey\[\] = ((?:"[a-zA-Z0-9+/]+"\s*)+);', driver)
    encoded = "".join(re.findall(r'"([^"]+)"', literal))
    data = json.loads((lib / "json" / (vault.ROOT + "getKey.json")).read_bytes())
    initial, = data["initialData"]
    group = [{"documents": initial["documents"], "local": encoded}]
    vault.fixtures(group)
    return group


def ejson(x):
    if type(x) is Binary:
        return {"$binary": {"base64": base64.b64encode(x.data).decode(), "subType": f"{x.subtype:02x}"}}
    if type(x) is Millis:
        return {"$date": {"$numberLong": str(x.value)}}
    if type(x) is Number:
        return x.value
    if type(x) is dict:
        result = {k: ejson(v) for k, v in x.items()}
        # The explicit and QE examples write zero in canonical Extended JSON.
        if "keyMaterial" in x and "masterKey" in x and type(x.get("status")) is int and x["status"] == 0:
            result["status"] = {"$numberInt": "0"}
        return result
    if type(x) is list:
        return list(map(ejson, x))
    return x


def generated_key(alt):
    fields = {"_id": "binData", "keyMaterial": "binData", "creationDate": "date",
              "updateDate": "date", "status": "int", "masterKey": "object"}
    key = {k: {"$$type": t} for k, t in fields.items()}
    if alt:
        key["keyAltNames"] = ["abc"]
    return key


def lookup(name, index, step):
    args = {k: v for k, v in step.request.items() if k in ("id", "keyAltName")}
    reply = step.expect.fields["reply"]
    if name == "deleteKey":
        reply = reply.fields
    op = {"name": name, "object": ENTITY, "arguments": args, "expectResult": reply or {"$$unsetOrMatches": None}}
    event, = step.expect.fields["events"]
    body = event["command"].fields.copy()
    if name == "removeKeyAltName" and index == 3 and args["keyAltName"] == vault.PRIMARY:
        # The published second operation omits the concern assertion.
        # Keep the stronger general requirement on the live call.
        del body["writeConcern"]
    return op, {"databaseName": event["database"], "command": body}


def projection(plan, name, index):
    docs, operations, events = [], [], []
    test = {"operations": operations, "expectEvents": [{"client": "client0", "events": events}]}
    for s in plan.steps:
        rule = s.rules[0]
        if rule == vault.SEED and s.command == "insert":
            docs = s.request["command"]["documents"]
        elif rule in (vault.READ, vault.DROP, vault.ALIAS):
            op, event = lookup(name, index, s)
            if rule == vault.ALIAS and operations:
                # After a prior modification the example checks the three
                # field types. The contract checks their original values.
                before = op["expectResult"]
                if (not isinstance(before["keyMaterial"], Binary) or
                        any(not isinstance(before[k], Millis) for k in ("creationDate", "updateDate"))):
                    raise ValueError("unproved key preimage types")
                op["expectResult"] = {**before, "keyMaterial": {"$$type": "binData"},
                                      "creationDate": {"$$type": "date"}, "updateDate": {"$$type": "date"}}
            operations.append(op)
            events.append({"commandStartedEvent": event})
        elif rule == vault.NEW and s.command == "insert":
            args = {"kmsProvider": "local"}
            if index == 1:
                args["opts"] = {"keyAltNames": ["abc"]}
            operations.append({"name": "createDataKey", "object": ENTITY, "arguments": args,
                               "expectResult": {"$$type": "binData"}})
            events.append({"commandStartedEvent": {"commandName": "insert"}})
        elif rule == vault.ALL:
            matches = [generated_key(index == 1) for _ in range(index)]
            operations.append({"name": name, "object": ENTITY, "expectResult": matches})
            event, = s.expect.fields["events"]
            events.append({"commandStartedEvent": {"databaseName": vault.DB, "command": event["command"].fields}})
        elif rule == vault.FINAL:
            cmd = s.request["command"]
            rows = s.expect.fields["reply"].fields["cursor"].fields["firstBatch"]
            if s.command == "aggregate" or "projection" in cmd:
                args = {k: v for k, v in cmd.items() if k in ("projection", "filter", "pipeline")}
                operations.append({"name": s.command, "object": "collection0", "arguments": args, "expectResult": rows})
                events.append({"commandStartedEvent": {"commandName": s.command}})
            elif outcome(name, index):
                test["outcome"] = [{**NAMESPACE, "documents": rows}]
    return ejson(docs), ejson(test)


def outcome(name, i):
    return (name == "deleteKey" or name == "addKeyAltName" and i == 0
            or name == "removeKeyAltName" and i < 2)


def checks(name, i):
    return CHECKS + (["vaultOutcome"] if outcome(name, i) else [])


def audit(plan, data, name, index):
    docs, test = projection(plan, name, index)
    expected = {"schemaVersion": "1.8", "runOnRequirements": GUARD, "createEntities": ENTITIES,
                "initialData": [{**NAMESPACE, "documents": docs}]}
    exact({k: v for k, v in data.items() if k not in ("description", "tests")}, expected)
    exact(len(data["tests"]), vault.KEYS[name])
    exact({k: v for k, v in data["tests"][index].items() if k != "description"}, test)


def extract(root, rows):
    for file, name in FILES.items():
        data = json.loads((root / "src/libmongoc/tests/json" / file).read_bytes())
        for i in range(vault.KEYS[name]):
            plan = vault.program(rows, name, i)
            audit(plan, data, name, i)
            yield {"suite": file.removesuffix(".json"), "testIndex": i, "history": plan.name,
                   "status": "checked", "assertions": checks(name, i)}


def sequence(name, index):
    if name == "getKeys":
        return ["createDataKey"] * index + [name]
    if name == "deleteKey":
        return [name] * (2 if index == 3 else 1)
    if name == "addKeyAltName":
        return [[name], [name, "find"], [name, name, "find"], [name, name, "aggregate"]][index]
    if name == "removeKeyAltName":
        return [[name], [name], [name, "find"], [name, name]][index]
    return [name]


def linked(row):
    name, i = FILES[row["suite"]], row["testIndex"]
    if (type(i) is not int or not 0 <= i < vault.KEYS[name] or row.get("gate") != "conditional"
            or row.get("testRequirements") is not None or row.get("ordinary") != []
            or row.get("topologies") != ["load-balanced", "replicaset", "sharded", "single"]
            or row.get("history") != f"vault-{name}-{i}" or row.get("checked") != checks(name, i)):
        raise ValueError("wrong key management source")
    exact(row.get("fileRequirements"), GUARD)
    exact(row.get("operations"), sequence(name, i))
    return row["history"]


def disposition(row, site):
    linked(row)
    name, i = FILES[row["suite"]], row["testIndex"]
    ops = sequence(name, i)
    prefix = f"/tests/{i}"
    group = prefix + "/expectEvents/0"
    expected = {group: ("eventGroups", "client0")}
    for pos, op in enumerate(ops):
        expected[f"{prefix}/operations/{pos}/expectResult"] = ("result", op)
        expected[f"{group}/events/{pos}"] = ("events", "commandStartedEvent")
    if outcome(name, i):
        expected[prefix + "/outcome/0"] = ("outcome", vault.COLL)
    kind = site["kind"]
    if (expected.get(site["path"]) != (kind, site["subject"])
            or kind in ("events", "eventGroups") and site.get("channel") != "command"
            or kind == "outcome" and site.get("database") != vault.DB
            or kind == "eventGroups" and (site.get("count") != len(ops) or site.get("ignoreExtra") is not False)):
        raise ValueError("unreviewed key vault assertion")
    return "modeled", "keyVault/" + kind
