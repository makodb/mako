"""Audit published log fields against generated predicates, after compilation."""

from copy import deepcopy
import json

from examples import asserted, implies
from mongo80 import command_logs as model
from mongo80 import discovery_logs, private_logs
from mongo80.terms import HexObjectId, IfPresent, Kind, Ref, SameInteger
import runner_skips
from unified import eligible


def audit_message(raw, row, db, collection):
    calls = row["calls"]
    if (set(raw) != {"level", "component", "data"} or raw["level"] != calls[model.LEVEL].lower()
            or raw["component"] != calls[model.COMPONENT]):
        raise ValueError("wrong log level or component")
    actual = calls[model.DATA]
    for key, value in raw["data"].items():
        if value == {"$$exists": False}:
            if key not in actual.absent or key in actual.fields:
                raise ValueError("unconstrained absent log field " + key)
            continue
        if key not in actual.fields:
            raise ValueError("missing log field " + key)
        term = actual.fields[key]
        if key == "serviceId" and value == {"$$type": "string"} and type(term) is HexObjectId:
            continue
        if key == "databaseName":
            if value != db or term != "contract":
                raise ValueError("unexpected log database")
        elif value == {"$$type": "string"} and term in (Kind.STRING, Kind.NONEMPTY):
            continue
        elif value == {"$$type": ["int", "long"]}:
            if not (term in (Kind.POSITIVE, Kind.INTEGER, Kind.INT64)
                    or type(term) is Ref and term.kind is Kind.INT64
                    or type(term) is SameInteger and term.reference.kind in (Kind.POSITIVE, Kind.INT64)):
                raise ValueError("unconstrained log integer " + key)
        elif value == {"$$type": ["double", "int", "long"]} and term is Kind.NONNEGATIVE_NUMBER:
            continue
        elif value == {"$$exists": True} and term is Kind.DOCUMENT:
            continue
        elif type(value) is dict and set(value) == {"$$matchAsDocument"}:
            if term is not Kind.NONEMPTY:
                raise ValueError("log document must originate from a string")
            document = deepcopy(value["$$matchAsDocument"])
            root = set(document) == {"$$matchAsRoot"}
            if root:
                document = document["$$matchAsRoot"]
            if document.get("$db") == db:
                document["$db"] = "contract"
            for verb in ("insert", "find"):
                if verb in document and document[verb] == collection[0]:
                    document[verb] = collection[1]
            asserted(document, row["parsed"][key], "log." + key, root=root)
        else:
            implies(value, term, "log." + key)


def inputs(data, name, i):
    test = data["tests"][i]
    gate = eligible(data, test)
    initial, = data["initialData"]
    client = {"id": "client", "observeLogMessages": {"command": "debug"}}
    db = {"id": "database", "client": "client", "databaseName": initial["databaseName"]}
    coll = {"id": "collection", "database": "database", "collectionName": initial["collectionName"]}
    if name == model.SILENT:
        client["useMultipleMongoses"] = False
        coll["collectionOptions"] = {"writeConcern": {"w": 0}}
    if (gate["gate"] != "candidate" or "single" not in gate["ordinary"]
            or set(initial) != {"databaseName", "collectionName", "documents"}
            or set(test) - {"description", "runOnRequirements", "operations", "expectLogMessages"}
            or data["createEntities"] != [{"client": client}, {"database": db}, {"collection": coll}]):
        raise ValueError("unreviewed logging setup")
    operations = []
    for op in test["operations"]:
        if (op["object"] != ("database" if op["name"] == "runCommand" else "collection")
                or set(op) - {"name", "object", "arguments", "expectResult", "expectError"}
                or {"expectResult", "expectError"} <= set(op)):
            raise ValueError("unreviewed logging operation")
        operations.append({"name": op["name"], "arguments": op["arguments"]})
    return {"suite": name, "testIndex": i, "documents": initial["documents"], "operations": operations}


def audit(data, i, plan):
    test = data["tests"][i]
    initial, = data["initialData"]
    measured = [s for s in plan.steps if model.OBSERVE in s.rules]
    checks = ["operationStatus", "commandLogs"]
    for op, call in zip(test["operations"], measured, strict=True):
        fields = call.expect.fields
        if model.GROUPS in call.rules:
            if "expectError" in op:
                if (op["expectError"] != {"isClientError": False} or fields["server"] != 0
                        or fields["domain"] != "server"):
                    raise ValueError("expected rejected bulk command")
            elif fields["server"] is not Kind.POSITIVE:
                raise ValueError("expected successful collection bulk")
        elif "expectError" in op:
            if (op["expectError"] not in ({"isError": True}, {"isClientError": False})
                    or fields["success"] is not False or fields["error"].fields["domain"] != "server"):
                raise ValueError("expected logged server error")
        elif fields["success"] is not True:
            raise ValueError("unexpected logged error")
        if "expectResult" in op:
            asserted(op["expectResult"], fields["rows"], "log.readback")
            checks.append("rows")
    group, = test["expectLogMessages"]
    expected = {"client": "client"}
    messages = [row for step in measured for row in step.expect.fields["logs"]]
    if model.UNACK in measured[0].rules:
        expected["ignoreExtraMessages"] = True
        messages = measured[0].expect.fields["logs"]
    if {k: v for k, v in group.items() if k != "messages"} != expected:
        raise ValueError("unreviewed log observer")
    for raw, row in zip(group["messages"], messages, strict=True):
        names = initial["collectionName"], plan.steps[0].request["collection"]
        audit_message(raw, row, initial["databaseName"], names)
    return checks


def extract(root):
    for name in model.SUITES:
        suite = model.ROOT + name
        data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
        for i, test in enumerate(data["tests"]):
            if name == model.SERVICE and eligible(data, test)["gate"] == "conditional":
                continue
            vector = inputs(data, name, i)
            plan = model.published(vector)
            checked = audit(data, i, plan)
            yield vector, {"suite": suite, "testIndex": i, "status": "checked",
                           "history": plan.name, "assertions": checked}


def driver_identifiers(root):
    """Keep the C command check independent of the supplemental CMAP identifier check."""
    folder = root / "src/libmongoc/tests/json" / model.ROOT
    data = json.loads((folder / "driver-connection-id.json").read_text())
    commands = json.loads((folder / "command.json").read_text())
    skips = runner_skips.parse((root / runner_skips.PATH).read_text())
    if ((("driver-connection-id", None), 69) not in skips or data["description"] != "driver-connection-id"
            or len(data["tests"]) != len(commands["tests"])):
        raise ValueError("review the driver connection identifier capability")
    for i, test in enumerate(data["tests"]):
        vector = inputs(data, model.COMMAND, i)
        if vector != inputs(commands, model.COMMAND, i):
            raise ValueError("driver id and command inputs have diverged")
        plan = model.published(vector)
        call, = (s for s in plan.steps if model.DRIVER in s.rules)
        projected = deepcopy(data)
        group, = projected["tests"][i]["expectLogMessages"]
        for raw, row in zip(group["messages"], call.expect.fields["logs"], strict=True):
            if (raw["data"].pop("driverConnectionId") != {"$$type": ["int", "long"]}
                    or row["calls"][model.DATA].fields.get("driverConnectionId") != IfPresent(Kind.INTEGER)):
                raise ValueError("changed driver id assertion")
        checked = audit(projected, i, plan)
        checked.append("optionalDriverId")
        yield {"suite": model.ROOT + "driver-connection-id", "testIndex": i, "status": "checked",
               "history": plan.name, "assertions": checked}


def discovery(root):
    for name in discovery_logs.SUITES:
        suite = model.ROOT + name
        source = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
        test, = source["tests"]
        gate = eligible(source, test)
        initial = name == discovery_logs.HANDSHAKE
        events = ["connectionCreatedEvent", "connectionReadyEvent"] if initial else ["serverDescriptionChangedEvent"]
        client = {"id": "client", "observeLogMessages": {"command": "debug"}, "observeEvents": events}
        database = {"id": "database", "client": "client", "databaseName": "logging-tests"}
        entities = [{"client": client}, {"database": database}]
        create = {"name": "createEntities", "object": "testRunner", "arguments": {"entities": entities}}
        waits = [{"name": "waitForEvent", "object": "testRunner",
                  "arguments": {"client": "client", "event": {event: {}}, "count": 1}} for event in events]
        ping = {"name": "runCommand", "object": "database",
                "arguments": {"commandName": "ping", "command": {"ping": 1}}}
        expected = [create, ping, *waits] if initial else [create, *waits, ping]
        if (gate["gate"] != "candidate" or "single" not in gate["ordinary"] or "createEntities" in source
                or "initialData" in source or set(test) != {"description", "operations", "expectLogMessages"}
                or test["operations"] != expected):
            raise ValueError("unreviewed discovery logging schedule")
        vector = {"suite": name, "testIndex": 0, "command": ping["arguments"]["command"]}
        plan = discovery_logs.published(vector)
        observed, = (s for s in plan.steps if discovery_logs.OPEN in s.rules)
        started, = (s for s in plan.steps if s.expect.fields.get("discovery"))
        if (not observed.expect.fields["success"] or started.expect.fields["discovery"] != discovery_logs.notifications()
                or initial != (started == observed) or plan.steps.index(started) > plan.steps.index(observed)
                or not initial and started.expect.fields["logs"] != []):
            raise ValueError("missing discovery witness")
        group, = test["expectLogMessages"]
        if set(group) != {"client", "messages"} or group["client"] != "client":
            raise ValueError("unexpected discovery logger")
        for raw, row in zip(group["messages"], observed.expect.fields["logs"], strict=True):
            audit_message(raw, row, database["databaseName"], (None, None))
        checks = ["operationStatus", "commandLogs", "connectionUse" if initial else "descriptionChanged"]
        yield vector, {"suite": suite, "testIndex": 0, "status": "checked",
                       "history": plan.name, "assertions": checks}


def redaction_message(raw, row, reply):
    calls = row["calls"]
    actual = calls[model.DATA]
    message = actual["message"]
    labels = {"message": message, "commandName": actual["commandName"]}
    expected = {"level": calls[model.LEVEL].lower(), "component": calls[model.COMPONENT]}
    if message == "Command started":
        labels["databaseName"] = actual["databaseName"]
    if message == "Command failed":
        masked = reply is not None
        expected["failureIsRedacted"] = masked
        labels["failure"] = {"$$exists": True}
        failure = actual["failure"]
        if masked:
            if (not reply["errmsg"] or failure != {k: reply[k] for k in private_logs.ALLOWED}
                    or type(failure) is not dict):
                raise ValueError("unconstrained server failure")
        elif failure.get("message") is not Kind.NONEMPTY or failure.get("domain") is not Kind.POSITIVE:
            raise ValueError("missing local error details")
    else:
        key = "command" if message == "Command started" else "reply"
        if actual[key] == "{}":
            if row["parsed"][key] != {}:
                raise ValueError("unconstrained empty log document")
            labels[key] = {"$$matchAsDocument": {}}
        else:
            if actual[key] is not Kind.NONEMPTY:
                raise ValueError("missing visible log document")
            labels[key] = {"$$matchAsDocument": {"$$matchAsRoot": row["parsed"][key].fields}}
    if raw != {**expected, "data": labels}:
        raise ValueError("unreviewed redaction message")


def redaction(root):
    suite = private_logs.SUITE
    data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
    if data["createEntities"] != [
            {"client": {"id": "client", "useMultipleMongoses": False, "observeLogMessages": {"command": "debug"},
                        "uriOptions": {"appName": private_logs.APPLICATION}}},
            {"client": {"id": "failPointClient", "useMultipleMongoses": False}},
            {"database": {"id": "database", "client": "client", "databaseName": private_logs.DATABASE}}]:
        raise ValueError("unreviewed private log setup")
    cases = {case.index: case for case in private_logs.CASES}
    for i, test in enumerate(data["tests"]):
        gate = eligible(data, test)
        meta = {"suite": suite, "testIndex": i}
        if gate["gate"] == "other-version":
            yield {**meta, "status": "other-version"}
            continue
        if (gate["gate"] != "candidate" or "single" not in gate["ordinary"]
                or set(test) - {"runOnRequirements"} != {"description", "operations", "expectLogMessages"}):
            raise ValueError("unreviewed private log profile")
        case = cases.pop(i)
        plan, script = case.compile()
        operations = list(test["operations"])
        checks = ["commandLogs", "operationStatus"]
        if case.close:
            name = script[0][0]["name"]
            target = {"failCommands": [name], "closeConnection": True}
            if name not in ("createUser", "updateUser"):
                target["appName"] = plan.application
            fault = {"configureFailPoint": "failCommand", "mode": {"times": 1}, "data": target}
            if operations.pop(0) != {"name": "failPoint", "object": "testRunner",
                                     "arguments": {"client": "failPointClient", "failPoint": fault}}:
                raise ValueError("unexpected connection loss")
            checks.append("faultPlacement")
        group, = test["expectLogMessages"]
        if set(group) != {"client", "messages"} or group["client"] != "client":
            raise ValueError("unreviewed redaction observer")
        messages = []
        calls = [s for s in plan.steps if s.command]
        for op, call, (event, reply) in zip(operations, calls, script, strict=True):
            name = event["name"]
            args = deepcopy(op["arguments"])
            if name == "authenticate":
                if not args["command"]["user"].startswith("CN="):
                    raise ValueError("expected inert subject")
                args["command"]["user"] = "CN=contract"
            if case.close:
                for key, marker in (("pwd", private_logs.PASSWORD), ("payload", private_logs.PAYLOAD)):
                    if key in args["command"]:
                        text = args["command"][key]
                        if type(text) is not str or not text:
                            raise ValueError("expected nonempty opaque command value")
                        args["command"][key] = marker
            expected = {"commandName": name, "command": event["command"].fields}
            outcome = call.expect.fields
            if (op["name"] != "runCommand" or op["object"] != "database"
                    or set(op) - {"name", "object", "arguments", "expectError"}
                    or args != expected or call.request["command"] != expected["command"]):
                raise ValueError("unexpected private command")
            if outcome["success"]:
                if "expectError" in op:
                    raise ValueError("unexpected rejected greeting")
            elif (op["expectError"] != {"isClientError": case.close}
                  or outcome["error"].fields["domain"] != ("other" if case.close else "server")):
                raise ValueError("wrong error origin")
            messages.extend((row, reply) for row in outcome["logs"])
        for raw, (row, reply) in zip(group["messages"], messages, strict=True):
            redaction_message(raw, row, reply)
        yield {**meta, "status": "checked", "history": plan.name, "assertions": checks}
    if cases:
        raise ValueError("missing driver log examples")
