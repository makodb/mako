"""Published projections for rewrap and one-shot key vault write errors."""

import base64
import json

from mongo80 import key_vault as v, vault_explicit as local, vault_writes as w
from mongo80.terms import Bind, IfPresent, Kind
import published_explicit as explicit
import published_vault as vault


FILES = {v.ROOT + k + ".json": k for k in (w.REWRAP, w.NAMED)}
FILES["read_write_concern/write-concern-errors/client-side-encryption.json"] = w.CONCERN
RAW = {"insertedCount": "nInserted", "deletedCount": "nRemoved", "matchedCount": "nMatched",
       "modifiedCount": "nModified", "upsertedCount": "nUpserted"}


def inputs(root):
    return {k: explicit.read(root, k)["initialData"][0]["documents"] for k in (w.REWRAP, w.NAMED)}


def selected(row):
    return row.get("suite") in FILES and row.get("testIndex") in w.TESTS[FILES[row["suite"]]]


def header(plan, name, row):
    named = name == w.NAMED
    client = {"id": "client0", "useMultipleMongoses": False} if name == w.CONCERN else vault.CLIENT
    opts = vault.OPTIONS.copy()
    if name != w.CONCERN:
        providers = explicit.providers(":name1" if named else "")
        opts["kmsProviders"] = providers
        if named:
            request, = (s.request for s in plan.steps if "providers" in s.request)
            key = request["providers"][local.SECOND]["key"]
            providers[local.SECOND] = {"key": base64.b64encode(key.data).decode("ascii")}
            providers["aws:name2"] = explicit.providers(":name2")["aws:name2"]
    entities = [{"client": client}, {"clientEncryption": {"id": vault.ENTITY, "clientEncryptionOpts": opts}}]
    if name != w.CONCERN:
        entities.extend(vault.ENTITIES[2:])
    seed, = (s.request["command"]["documents"] for s in plan.steps if v.SEED in s.rules and s.command == "insert")
    original = row[name] if name != w.CONCERN else [row["documents"][1]]
    vault.exact(vault.ejson(seed), vault.ejson(v.decoded(original)))
    return {"schemaVersion": "1.18" if named else "1.8", "runOnRequirements": vault.GUARD,
            "createEntities": entities, "initialData": [{**vault.NAMESPACE, "documents": original}]}


def result(expect):
    if "reply" in expect.absent:
        return {"$$exists": False}
    data = expect.fields["reply"].fields
    if data["upserted"] != IfPresent([]):
        raise ValueError("unproved empty upsert IDs")
    return {**{key: data[field] for key, field in RAW.items()},
            "upsertedIds": {}, "insertedIds": {"$$unsetOrMatches": {}}}


def expected_event(event):
    cmd = event["command"].fields
    if event["name"] == "update":
        item, = cmd["updates"]
        q, update = item.fields["q"], item.fields["u"]
        fields = update["$set"]
        material = fields["keyMaterial"]
        if not Kind.UUID.accepts(q["_id"]) or not isinstance(material, Bind) or material.kind != Kind.BINARY:
            raise ValueError("unverified rewrap key types")
        change = {**fields, "keyMaterial": {"$$type": "binData"}}
        entry = {"q": {"_id": {"$$type": "binData"}}, "u": {**update, "$set": change}}
        for field in ("multi", "upsert"):
            if item.fields[field] != IfPresent(False):
                raise ValueError("unverified rewrap statement")
            entry[field] = {"$$unsetOrMatches": False}
        cmd = {**cmd, "updates": [entry]}
    return {"commandStartedEvent": {"databaseName": event["database"], "command": cmd}}


def rewrap(plan):
    step, = (s for s in plan.steps if s.request["api"] == v.PREFIX + "rewrap_many_datakey")
    inspect, = (s for s in plan.steps if s.request["api"] == v.PREFIX + w.META + "get_bulk_write_result")
    args = {"filter": step.request["filter"], "opts": {"provider": step.request["provider"]}}
    op = {"name": w.REWRAP, "object": vault.ENTITY, "arguments": args,
          "expectResult": {"bulkWriteResult": result(inspect.expect)}}
    events = list(map(expected_event, step.expect.fields["events"]))
    return {"operations": [op], "expectEvents": [{"client": "client0", "events": events}]}


def concern(plan, i):
    on, off = [s.request["command"] for s in plan.steps if w.CONTROL in s.rules]
    fail = {"name": "failPoint", "object": "testRunner", "arguments": {"client": "client0", "failPoint": on}}
    op, = (s for s in plan.steps if w.FAILURE in s.rules)
    args = {k: val for k, val in op.request.items() if k in ("id", "keyAltName")}
    if i == 0:
        args = {"filter": op.request["filter"], "opts": {"provider": op.request["provider"]}}
    if i == 1:
        args = {"kmsProvider": op.request["provider"]}
    error = op.expect.fields["error"]
    if op.expect.fields["success"] is not False or off != w.faults.disable(on):
        raise ValueError("incorrect write concern error program")
    check = {"isError": True} if error is Kind.POSITIVE else {"errorCode": error}
    test = {"name": w.METHODS[i], "object": vault.ENTITY, "arguments": args, "expectError": check}
    return {"operations": [fail, test]}


def checks(name):
    if name == w.CONCERN:
        return ["explicitEncryption", "keyVault", "failPoint", "operationError"]
    return vault.CHECKS


def audit(plan, data, name, i, row):
    vault.exact({k: val for k, val in data.items() if k not in ("description", "tests")}, header(plan, name, row))
    test = concern(plan, i) if name == w.CONCERN else rewrap(plan)
    vault.exact({k: val for k, val in data["tests"][i].items() if k != "description"}, vault.ejson(test))


def extract(root, rows):
    row, = rows
    for file, name in FILES.items():
        data = json.loads((root / "src/libmongoc/tests/json" / file).read_bytes())
        for i in w.TESTS[name]:
            plan = w.program(row, name, i)
            audit(plan, data, name, i, row)
            yield {"suite": file.removesuffix(".json"), "testIndex": i, "history": plan.name,
                   "status": "checked", "assertions": checks(name)}


def linked(row):
    name, i = FILES[row["suite"]], row["testIndex"]
    if (type(i) is not int or i not in w.TESTS[name] or row.get("gate") != "conditional"
            or row.get("testRequirements") is not None or row.get("ordinary") != []
            or row.get("topologies") != ["load-balanced", "replicaset", "sharded", "single"]
            or row.get("history") != f"vault-{name}-{i}" or row.get("checked") != checks(name)):
        raise ValueError("incorrect vault write source")
    vault.exact(row.get("fileRequirements"), vault.GUARD)
    vault.exact(row.get("operations"), ["failPoint", w.METHODS[i]] if name == w.CONCERN else [w.REWRAP])
    return row["history"]


def installed(row):
    return selected(row) and FILES[row["suite"]] == w.CONCERN


def profile(row):
    return w.replica.VAULT_FAULTS if FILES[row["suite"]] == w.CONCERN else v.PROFILE


def disposition(row, site):
    linked(row)
    name, i = FILES[row["suite"]], row["testIndex"]
    prefix = f"/tests/{i}"
    count = 2 if name == w.NAMED else 1
    if name == w.CONCERN:
        expected = {prefix + "/operations/0": ("success", "failPoint"),
                    prefix + "/operations/1/expectError": ("error", w.METHODS[i])}
    else:
        group = prefix + "/expectEvents/0"
        expected = {prefix + "/operations/0/expectResult": ("result", w.REWRAP), group: ("eventGroups", "client0")}
        for j in range(count):
            expected[f"{group}/events/{j}"] = ("events", "commandStartedEvent")
    kind = site["kind"]
    if (expected.get(site["path"]) != (kind, site["subject"])
            or kind in ("eventGroups", "events") and site.get("channel") != "command"
            or kind == "eventGroups" and (site.get("count") != count or site.get("ignoreExtra") is not False)):
        raise ValueError("unreviewed vault write assertion")
    return "modeled", "serverInstallation" if site["subject"] == "failPoint" else "vaultWrite/" + kind
