"""Audit versioned CRUD assertions separately from the exported operation inputs."""

from copy import deepcopy
import json

from examples import implies, require_success
from mongo80 import api_peer, api_programs
from mongo80.terms import Ref, TextIncludes
from unified import eligible


def audit(test, operation, plan, initial):
    call, = (c for c in plan.steps if "client.api_program" in c.rules)
    observed = call.expect.fields
    setup, = (s for s in plan.steps if s.command == "insert" and "client.batch" in s.rules
              and "client.api_program" not in s.rules)
    target = setup.request["collection"]
    source = initial["collectionName"]
    namespace = initial["databaseName"] + "." + source
    group, = test["expectEvents"]
    if set(group) != {"client", "events"} or group["client"] != "client":
        raise ValueError("unexpected versioned observation")
    for raw, event in zip(group["events"], observed["events"], strict=True):
        expected = deepcopy(raw["commandStartedEvent"])
        command = expected.pop("command")
        name = next(iter(command))
        if name != event["name"] or set(expected) - {"commandName", "databaseName"}:
            raise ValueError("unexpected versioned command")
        if command[name] == source:
            command[name] = target
        for item in command.get("nsInfo", []):
            if item["ns"] != namespace:
                raise ValueError("unexpected versioned namespace")
            item["ns"] = "contract." + target
        if expected.get("commandName", name) != name or expected.get("databaseName", event["database"]) != event["database"]:
            raise ValueError("unexpected duplicate command metadata")
        implies(command, event["command"], plan.name + "." + name)
    assertions = ["apiFields", "started"]
    if "expectResult" in operation:
        key = {"find": "rows", "clientBulkWrite": "result"}[operation["name"]]
        implies(operation["expectResult"], observed[key], plan.name + ".result")
        assertions.append("result")
    if "expectError" in operation:
        errors = operation["expectError"]
        if set(errors) - {"isError", "errorContains", "errorCodeName"} or not errors.get("isError", True):
            raise ValueError("unsupported versioned error")
        if observed["success"] is not False:
            raise ValueError("missing versioned failure")
        key = "errorReply" if call.command == "aggregate" else "reply"
        implies({"codeName": errors["errorCodeName"]}, observed[key], plan.name + ".error")
        if "errorContains" in errors:
            message = observed["error"].fields["message"]
            if type(message) is not TextIncludes or errors["errorContains"] not in message.fragments:
                raise ValueError("missing published error fragment")
        assertions.append("error")
    else:
        require_success(call)
        assertions.append("operationStatus")
    return assertions


def program(data, index, strict, catalog):
    test = data["tests"][index]
    gate = eligible(data, test)
    if gate["gate"] != "candidate":
        raise ValueError("unreviewed Stable API profile")
    client, database, admin, collection = data["createEntities"]
    initial, = data["initialData"]
    if (client["client"]["id"] != "client" or client["client"]["observeEvents"] != ["commandStartedEvent"]
            or set(client["client"]) != {"id", "observeEvents", "serverApi"}
            or database != {"database": {"id": "database", "client": "client", "databaseName": initial["databaseName"]}}
            or admin != {"database": {"id": "adminDatabase", "client": "client", "databaseName": "admin"}}
            or collection != {"collection": {"id": "collection", "database": "database",
                                               "collectionName": initial["collectionName"]}}):
        raise ValueError("unknown versioned entity graph")
    operation, = test["operations"]
    if set(operation) - {"name", "object", "arguments", "expectResult", "expectError"}:
        raise ValueError("unexpected Stable API operation metadata")
    owner = {"client": "client", "collection": "collection", "adminDatabase": "admin"}[operation["object"]]
    vector = {"strict": strict, "testIndex": index, "serverApi": client["client"]["serverApi"],
              "owner": owner, "operation": operation["name"], "documents": initial["documents"],
              "namespace": initial["databaseName"] + "." + initial["collectionName"],
              "arguments": operation["arguments"]}
    plan = api_programs.published(vector, catalog)
    return vector, plan.name, audit(test, operation, plan, initial)


def promote(root, audits, catalog):
    folder = root / "src/libmongoc/tests/json"
    cache = {}
    for row in audits:
        suite = row["suite"]
        if not suite.startswith("versioned_api/crud-api-version-1"):
            continue
        if suite not in cache:
            cache[suite] = json.loads((folder / (suite + ".json")).read_text())
        vector, name, assertions = program(cache[suite], row["testIndex"], suite.endswith("-strict"), catalog)
        row.update(history=name, assertions=assertions)
        yield vector


def extract(root):
    suite = "versioned_api/transaction-handling"
    data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
    initial, = data["initialData"]
    client, database, collection, session = data["createEntities"]
    if (client != {"client": {"id": "client", "observeEvents": ["commandStartedEvent"], "serverApi": {"version": "1"}}}
            or database != {"database": {"id": "database", "client": "client", "databaseName": initial["databaseName"]}}
            or collection != {"collection": {"id": "collection", "database": "database",
                                               "collectionName": initial["collectionName"]}}
            or session != {"session": {"id": "session", "client": "client"}}):
        raise ValueError("unknown versioned transaction entities")
    for index, test in enumerate(data["tests"]):
        gate = eligible(data, test)
        if gate["gate"] != "candidate" or "replicaset" not in gate["ordinary"]:
            raise ValueError("unreviewed transaction gate")
        first, *inserts, last = test["operations"]
        if (first != {"name": "startTransaction", "object": "session"}
                or last != {"name": last["name"], "object": "session"}):
            raise ValueError("unexpected transaction boundaries")
        for insert in inserts:
            if (set(insert) != {"name", "object", "arguments", "expectResult"}
                    or insert["object"] != "collection" or insert["name"] != "insertOne"
                    or set(insert["arguments"]) != {"session", "document"}
                    or insert["arguments"]["session"] != "session"):
                raise ValueError("unexpected transaction statement")
        vector = {"serverApi": client["client"]["serverApi"], "documents": initial["documents"],
                  "inserts": [op["arguments"]["document"] for op in inserts], "finish": last["name"]}
        plan = api_programs.transaction(vector)
        steps = [s for s in plan.steps if "client.api_transaction" in s.rules]
        session_id, = (s.expect.fields["lsid"]["id"] for s in plan.steps if "client.session_id" in s.rules)
        observers, = test["expectEvents"]
        if set(observers) != {"client", "events"} or observers["client"] != "client":
            raise ValueError("unknown transaction observer")
        start, = (s for s in plan.steps if "client.txn_begin" in s.rules)
        require_success(start)
        if start.expect.fields["events"]:
            raise ValueError("unexpected event before transaction statements")
        for raw, step in zip(observers["events"], steps, strict=True):
            require_success(step)
            if set(raw) != {"commandStartedEvent"} or set(raw["commandStartedEvent"]) != {"command"}:
                raise ValueError("unexpected versioned transaction event")
            sent, = step.expect.fields["events"]
            published = deepcopy(raw["commandStartedEvent"]["command"])
            if published.pop("lsid") != {"$$sessionLsid": "session"}:
                raise ValueError("missing session identity assertion")
            if sent["command"].fields["lsid"] != {"id": Ref(session_id.name)}:
                raise ValueError("transaction session identity not bound")
            if published.get("insert") == initial["collectionName"]:
                published["insert"] = step.request["collection"]
            implies(published, sent["command"], plan.name + ".started")
        for insert, step in zip(inserts, steps[:-1], strict=True):
            result = insert["expectResult"]
            if set(result) != {"$$unsetOrMatches"}:
                raise ValueError("unreviewed transaction result matcher")
            implies(result["$$unsetOrMatches"], step.expect.fields["reply"], plan.name + ".result")
        yield vector, {"suite": suite, "testIndex": index, "status": "checked",
                       "assertions": ["apiFields", "started", "session", "result", "operationStatus"],
                       "history": plan.name, "events": len(steps)}


def helper_cases(root):
    """Check guarded examples against the private peer script only."""
    folder = root / "src/libmongoc/tests/json/versioned_api"
    for case in api_peer.CASES:
        if case.suite is None:
            continue
        data = json.loads((folder / (case.suite + ".json")).read_text())
        test = data["tests"][case.index]
        file_requirement, = data["runOnRequirements"]
        if (eligible(data, test)["gate"] != "conditional"
                or file_requirement["serverParameters"] != case.parameters
                or any(type(v) is not bool for v in file_requirement["serverParameters"].values())):
            raise ValueError("unreviewed versioned helper gate")
        client = {"id": "client", "observeEvents": ["commandStartedEvent"]}
        if case.config is not None:
            client["serverApi"] = case.config
        database = {"id": "database", "client": "client", "databaseName": api_peer.DATABASE}
        if data["createEntities"] != [{"client": client}, {"database": database}]:
            raise ValueError("unreviewed generic command entity")
        operation, = test["operations"]
        expected = {"commandName": next(iter(case.body)), "command": case.body}
        if (operation["name"] != "runCommand" or operation["object"] != "database"
                or operation["arguments"] != expected):
            raise ValueError("versioned command arguments changed")
        plan, replies = case.compile()
        observed = plan.steps[-1].expect.fields
        event, = observed["events"]
        group, = test["expectEvents"]
        published, = group["events"]
        match = published["commandStartedEvent"]
        if (set(group) != {"client", "events"} or set(published) != {"commandStartedEvent"}
                or set(match) - {"command", "commandName", "databaseName"}
                or group["client"] != "client" or match.get("databaseName", event["database"]) != event["database"]
                or match.get("commandName", event["name"]) != event["name"]):
            raise ValueError("unknown command observer")
        implies(match["command"], event["command"], plan.name + ".command")
        issue = operation["expectError"]
        if (set(issue) - {"isError", "isClientError", "errorCodeName", "errorContains"}
                or issue["isError"] is not True or issue.get("isClientError", False) is not False
                or observed["success"] is not False or observed["error"].fields["domain"] != "server"):
            raise ValueError("missing published server error")
        if "errorCodeName" in issue:
            implies({"codeName": issue["errorCodeName"]}, observed["reply"], plan.name + ".error")
        if "errorContains" in issue:
            message = observed["error"].fields["message"]
            if (type(message) is not TextIncludes or issue["errorContains"] not in message.fragments
                    or issue["errorContains"] not in replies[0]["errmsg"]):
                raise ValueError("missing helper error fragment")
        yield {"suite": "versioned_api/" + case.suite, "testIndex": case.index, "status": "checked",
               "history": plan.name, "events": 1, "assertions": ["apiFields", "started", "error"]}
