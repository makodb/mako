"""Audit libmongoc's transaction commit schedules independently of deployment."""

from copy import deepcopy
import json

from examples import implies, require_success
from mongo80 import commit_programs as model
from mongo80.terms import Kind, Long, Ref, TextIncludes, check
from unified import eligible


def inputs(data, test, index):
    gate = eligible(data, test)
    if gate["gate"] != "candidate" or "replicaset" not in gate["ordinary"]:
        raise ValueError("unexpected transaction guard")
    seed, = data["initialData"]
    if seed["documents"]:
        raise ValueError("commit requires an initially empty collection")
    entities = []
    for suffix in ("0", "1"):
        client = {"id": "client" + suffix, "observeEvents": ["commandStartedEvent"], "useMultipleMongoses": False}
        if suffix == "1":
            client["uriOptions"] = {"retryWrites": False}
        entities += [{"client": client},
                     {"database": {"id": "database" + suffix, "client": client["id"], "databaseName": seed["databaseName"]}},
                     {"collection": {"id": "collection" + suffix, "database": "database" + suffix,
                                     "collectionName": seed["collectionName"]}},
                     {"session": {"id": "session" + suffix, "client": client["id"]}}]
    if data["createEntities"] != entities:
        raise ValueError("unrecognized commit session entities")
    owner = test["operations"][0]["object"]
    if owner not in ("session0", "session1"):
        raise ValueError("first commit operation requires a session")
    steps = []
    for op in test["operations"]:
        args = dict(op.get("arguments", {}))
        if set(op) - {"object", "name", "arguments", "expectResult", "expectError"}:
            raise ValueError("unexpected commit operation metadata")
        if op["name"] == "insertOne":
            if op["object"] != "collection" + owner[-1] or args.pop("session") != owner:
                raise ValueError("transaction insert on a different session")
        elif op["object"] != owner:
            raise ValueError("unexpected transaction owner")
        steps.append({"name": op["name"], "arguments": args})
    return {"testIndex": index, "steps": steps, "retryWrites": owner == "session0"}, owner


def audit_op(op, step):
    fields = step.expect.fields
    if "expectError" in op:
        issue = op["expectError"]
        if fields["success"] is not False:
            raise ValueError("missing transaction error")
        if set(issue) == {"errorContains"}:
            message = fields["error"].fields["message"]
            if (not fields["error"].fields["invalidState"] or type(message) is not TextIncludes
                    or not any(issue["errorContains"].casefold() in text.casefold() for text in message.fragments)):
                raise ValueError("missing case-insensitive transaction error fragment")
            return "invalidState"
        if (set(issue) != {"errorLabelsOmit"} or set(issue["errorLabelsOmit"]) != set(model.LABELS)
                or any(fields["commitLabels"][key] is not False for key in issue["errorLabelsOmit"])):
            raise ValueError("missing commit label assertions")
        return "labelOmissions"
    require_success(step)
    if "expectResult" in op:
        result = op["expectResult"]
        if op["name"] != "insertOne" or set(result) != {"$$unsetOrMatches"}:
            raise ValueError("unsupported transaction result")
        implies(result["$$unsetOrMatches"], fields["reply"], "insertOne.result")
        return "insertResult"
    return "operationStatus"


def audit_events(owner, source, test, plan, observed, *, client=None):
    if "expectEvents" not in test:
        return []
    group, = test["expectEvents"]
    observer = client if client is not None else owner.replace("session", "client", 1)
    if set(group) != {"client", "events"} or group["client"] != observer:
        raise ValueError("unrecognized transaction observer")
    session, = (s.expect.fields["lsid"]["id"] for s in plan.steps if "client.session_id" in s.rules)
    entries = [(step, e) for step in observed for e in step.expect.fields["events"]]
    for raw, (step, event) in zip(group["events"], entries, strict=True):
        start = raw["commandStartedEvent"]
        published = deepcopy(start["command"])
        name = event["name"]
        db = source["databaseName"] if event["database"] == "contract" else event["database"]
        cmd = event["command"]
        if (set(raw) != {"commandStartedEvent"} or set(start) != {"commandName", "databaseName", "command"}
                or start["commandName"] != name or start["databaseName"] != db
                or published.pop("lsid") != {"$$sessionLsid": owner} or cmd.fields["lsid"] != {"id": Ref(session.name)}):
            raise ValueError("wrong transaction event identity")
        if name == "insert":
            if published["insert"] != source["collectionName"]:
                raise ValueError("unexpected transaction collection")
            published["insert"] = step.request["collection"]
        if name == "bulkWrite":
            item, = published["nsInfo"]
            target, = cmd.fields["nsInfo"]
            if (item["ns"] != source["databaseName"] + "." + source["collectionName"]
                    or target["ns"] != "contract." + plan.steps[-1].request["collection"]):
                raise ValueError("unrecognized transaction bulk namespace")
            item["ns"] = target["ns"]
        number = published["txnNumber"]
        if type(number) is dict and set(number) == {"$numberLong"}:
            actual = cmd.fields["txnNumber"]
            if type(actual) is not Long or str(actual) != number["$numberLong"]:
                raise ValueError("unexpected transaction number or integer width")
            del published["txnNumber"]
        concern = published.get("readConcern", {})
        if "recoveryToken" in published:
            from mongo80 import pinning
            token = cmd.fields.get("recoveryToken")
            if (name not in ("commitTransaction", "abortTransaction")
                    or published.pop("recoveryToken") not in ({"$$exists": True}, {"$$type": "object"})
                    or token != pinning.TOKEN or token.kind is not Kind.DOCUMENT):
                raise ValueError("expected a bound recovery token")
        if concern.get("afterClusterTime") == {"$$exists": True}:
            if type(cmd.fields["readConcern"]["afterClusterTime"]) is not Ref:
                raise ValueError("expected bound operation time")
            del concern["afterClusterTime"]
        implies(published, cmd, plan.name + "." + name)
    return ["commandEvents"]


def extract(root):
    data = json.loads((root / "src/libmongoc/tests/json" / (model.SUITE + ".json")).read_text())
    source, = data["initialData"]
    for i, test in enumerate(data["tests"]):
        vector, owner = inputs(data, test, i)
        plan, offsets = model.compile_program(vector)
        observed = [plan.steps[k] for k in offsets]
        assertions = [audit_op(op, step) for op, step in zip(test["operations"], observed, strict=True)]
        assertions += audit_events(owner, source, test, plan, observed)
        if "outcome" in test:
            entry, = test["outcome"]
            if any(entry[k] != source[k] for k in ("databaseName", "collectionName")):
                raise ValueError("unexpected transaction outcome namespace")
            check(entry["documents"], plan.steps[-1].expect.fields["rows"], {}, plan.name)
            assertions.append("finalDocuments")
        yield vector, {"suite": model.SUITE, "testIndex": i, "status": "checked", "history": plan.name,
                       "assertions": list(dict.fromkeys(assertions))}
