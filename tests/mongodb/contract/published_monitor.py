"""Verify the selected public command events of the C monitoring suites."""

from copy import deepcopy
import json

from examples import asserted, implies
from mongo80 import client_metadata, monitored_concern, monitored_reads, monitored_writes, private_events
from mongo80.terms import Bind, Contains, Kind, Ref
from unified import eligible


def identical_suites(root, audits):
    """Reuse an existing audit only for a byte-identical published suite."""
    base = root / "src/libmongoc/tests/json"
    for name in ("find", "server-connection-id", "redacted-commands", "writeConcernError"):
        suite = "command_monitoring/unified/" + name
        duplicate = "command-logging-and-monitoring/monitoring/" + name
        source = (base / (suite + ".json")).read_bytes()
        if source != (base / (duplicate + ".json")).read_bytes():
            raise ValueError("monitoring suites have diverged: " + name)
        reviewed = [a for a in audits if a["suite"] == suite]
        if [a["testIndex"] for a in reviewed] != list(range(len(json.loads(source)["tests"]))):
            raise ValueError("incomplete monitoring audit: " + name)
        for row in reviewed:
            yield {**row, "suite": duplicate}


def metadata(root):
    suite = "mongodb-handshake/metadata-not-propagated"
    data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
    test, = data["tests"]
    client, database = data["createEntities"]
    if ("single" not in eligible(data, test)["ordinary"]
            or client != {"client": {"id": "client", "useMultipleMongoses": False, "observeEvents": [
                "commandSucceededEvent", "commandFailedEvent", "connectionClosedEvent", "connectionCreatedEvent"]}}
            or database != {"database": {"id": "database", "client": "client",
                                         "databaseName": client_metadata.DATABASE}}):
        raise ValueError("unreviewed metadata client")
    plan, _ = client_metadata.PUBLISHED.compile()
    ops = []
    succeeded = []
    for step in plan.steps:
        if step.request["api"] == client_metadata.APPEND:
            options = {k: v for k, v in step.request.items() if k != "api"}
            ops.append({"name": "appendMetadata", "object": "client", "arguments": {"driverInfoOptions": options}})
        elif step.command:
            args = {"commandName": step.command, "command": step.request["command"]}
            implies({"ok": 1}, step.expect.fields["reply"], plan.name)
            ops.append({"name": "runCommand", "object": "database", "arguments": args, "expectResult": {"ok": 1}})
            _, done = step.expect.fields["callbacks"]
            name = done["calls"]["mongoc_apm_command_succeeded_get_command_name"]
            succeeded.append({"commandSucceededEvent": {"commandName": name}})
        else:
            continue
        if step.expect.fields["success"] is not True:
            raise ValueError("expected successful metadata step")
    if (test["operations"] != ops or test["expectEvents"] != [
            {"client": "client", "eventType": "cmap", "events": [{"connectionCreatedEvent": {}}]},
            {"client": "client", "eventType": "command", "events": succeeded}]):
        raise ValueError("changed client metadata assertions")
    # Only the private socket observes the connection lifecycle. The C
    # command callbacks do not establish coverage of CMAP event delivery.
    return {"suite": suite, "testIndex": 0, "status": "checked", "history": plan.name,
            "assertions": ["commandResults", "commandEvents", "singleSocket"]}


def assertion(raw, event, initial, target):
    phase = event["phase"]
    calls = event["calls"]
    prefix = "mongoc_apm_command_" + phase + "_get_"
    expected = deepcopy(raw["command" + phase.capitalize() + "Event"])
    database = initial["databaseName"]
    source = initial["collectionName"]
    if (expected.pop("commandName") != calls[prefix + "command_name"]
            or expected.pop("databaseName", database) != database
            or calls[prefix + "database_name"] != "contract"):
        raise ValueError("unexpected APM namespace")
    if "hasServerConnectionId" in expected:
        reference = calls[prefix + "server_connection_id_int64"]
        if expected.pop("hasServerConnectionId") is not True or reference != Ref("connection", Kind.POSITIVE):
            raise ValueError("missing connection id constraint")
    if "command" in expected:
        doc = expected.pop("command")
        cmd = calls[prefix + "command"]
        if doc.get("find") == source:
            doc["find"] = target
        if doc.get("collection") == source:
            doc["collection"] = target
        if cmd.fields.get("getMore") == Ref("cursor", Kind.LIVE_CURSOR):
            cmd = Contains({**cmd.fields, "getMore": Kind.LIVE_CURSOR}, cmd.absent)
        implies(doc, cmd, "started.command")
    if "reply" in expected:
        reply = calls[prefix + "reply"]
        doc = expected.pop("reply")
        cursor = doc["cursor"]
        if cursor["ns"] != database + "." + source:
            raise ValueError("incorrect published cursor namespace")
        cursor["ns"] = "contract." + target
        model = reply.fields["cursor"].fields
        if model["id"] == Bind("cursor", Kind.LIVE_CURSOR):
            reply = Contains({**reply.fields, "cursor": {**model, "id": Kind.LIVE_CURSOR}})
        implies(doc, reply, "succeeded.reply")
    if expected:
        raise ValueError("unknown monitoring assertion")


def extract(root):
    for name in ("find", "server-connection-id"):
        suite = "command_monitoring/unified/" + name
        data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
        initial, = data["initialData"]
        events = ["commandStartedEvent", "commandSucceededEvent", "commandFailedEvent"]
        if data["createEntities"] != [
                {"client": {"id": "client", "observeEvents": events}},
                {"database": {"id": "database", "client": "client", "databaseName": initial["databaseName"]}},
                {"collection": {"id": "collection", "database": "database", "collectionName": initial["collectionName"]}}]:
            raise ValueError("unreviewed command monitoring entities")
        for i, test in enumerate(data["tests"]):
            gate = eligible(data, test)
            meta = {"suite": suite, "testIndex": i}
            if gate["gate"] == "other-version":
                yield None, {**meta, "status": "other-version"}
                continue
            if gate["gate"] != "candidate" or "single" not in gate["ordinary"]:
                raise ValueError("unknown command monitoring precondition")
            steps = []
            for op in test["operations"]:
                if (op["object"] != "collection" or set(op) - {"object", "name", "arguments", "expectError"}):
                    raise ValueError("invalid monitored operation")
                steps.append({"name": op["name"], "arguments": op["arguments"]})
            vector = {"suite": name, "testIndex": i, "documents": initial["documents"], "operations": steps}
            plan = monitored_reads.published(vector)
            measured = [s for s in plan.steps if any(k.startswith("client.apm_") and k not in (
                "client.apm_pair", "client.apm_connection", "client.apm_copy") for k in s.rules)]
            group, = test["expectEvents"]
            if set(group) != {"client", "events"} or group["client"] != "client":
                raise ValueError("unreviewed event observer")
            for op, call in zip(test["operations"], measured, strict=True):
                issue = op.get("expectError")
                if issue is not None:
                    if issue not in ({"isError": True}, {"isClientError": False}):
                        raise ValueError("unreviewed monitored error")
                    if call.expect.fields["success"] or call.expect.fields["error"].fields["domain"] != "server":
                        raise ValueError("expected server rejection")
                elif not call.expect.fields["success"]:
                    raise ValueError("unexpected monitoring rejection")
            callbacks = [e for s in measured for e in s.expect.fields["callbacks"]]
            for published, event in zip(group["events"], callbacks, strict=True):
                assertion(published, event, initial, measured[0].request["collection"])
            yield vector, {**meta, "status": "checked", "assertions": ["operationStatus", "commandEvents"],
                           "events": len(callbacks), "history": plan.name}


def audit_write(call, group, initial):
    if set(group) != {"client", "events"} or group["client"] != "client":
        raise ValueError("unreviewed write observer")
    for raw, callback in zip(group["events"], call.expect.fields["callbacks"], strict=True):
        phase = callback["phase"]
        prefix = "mongoc_apm_command_" + phase + "_get_"
        calls = callback["calls"]
        key = "command" if phase == "started" else "reply"
        labels = {"commandName": calls[prefix + "command_name"]}
        if phase == "started":
            labels["databaseName"] = initial["databaseName"]
        (event, details), = raw.items()
        if (event != "command" + phase.capitalize() + "Event" or calls[prefix + "database_name"] != "contract"
                or {k: v for k, v in details.items() if k != key} != labels):
            raise ValueError("unreviewed monitored write event")
        doc = dict(details[key])
        if phase == "started":
            if doc[call.command] != initial["collectionName"]:
                raise ValueError("wrong write collection")
            doc[call.command] = call.request["collection"]
        asserted(doc, calls[prefix + key], event + "." + key)


def writes(root):
    for name in monitored_writes.METHODS:
        suite = "command-logging-and-monitoring/monitoring/" + name
        data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
        initial, = data["initialData"]
        events = ["commandStartedEvent", "commandSucceededEvent", "commandFailedEvent"]
        if set(initial) != {"databaseName", "collectionName", "documents"} or data["createEntities"] != [
                {"client": {"id": "client", "observeEvents": events}},
                {"database": {"id": "database", "client": "client", "databaseName": initial["databaseName"]}},
                {"collection": {"id": "collection", "database": "database",
                                "collectionName": initial["collectionName"]}}]:
            raise ValueError("unreviewed monitored write inputs")
        for i, test in enumerate(data["tests"]):
            gate = eligible(data, test)
            op, = test["operations"]
            group, = test["expectEvents"]
            if (gate["gate"] != "candidate" or "single" not in gate["ordinary"]
                    or set(test) != {"description", "operations", "expectEvents"}
                    or op["object"] != "collection" or op["name"] != name
                    or set(op) - {"object", "name", "arguments", "expectError"}):
                raise ValueError("unreviewed monitored write")
            vector = {"suite": name, "testIndex": i, "documents": initial["documents"],
                      "arguments": op["arguments"]}
            plan = monitored_writes.published(vector)
            call, = (s for s in plan.steps if monitored_writes.RULE in s.rules)
            result = call.expect.fields
            if "expectError" in op:
                if (op["expectError"] != {"isClientError": False} or result["success"] is not False
                        or result["error"].fields["domain"] != "server"):
                    raise ValueError("expected a server write error")
            elif result["success"] is not True:
                raise ValueError("expected successful monitored write")
            audit_write(call, group, initial)
            yield vector, {"suite": suite, "testIndex": i, "status": "checked", "history": plan.name,
                           "assertions": ["commandEvents", "operationStatus"], "events": len(group["events"])}


def visibility(root):
    suite = "command_monitoring/unified/redacted-commands"
    data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
    client, db = data["createEntities"]
    if (client["client"] != {"id": "client", "observeEvents": ["commandStartedEvent", "commandSucceededEvent"],
                              "observeSensitiveCommands": True}
            or db["database"] != {"client": "client", "id": "database", "databaseName": private_events.DATABASE}):
        raise ValueError("unreviewed visibility observer")
    cases = {case.index: case for case in private_events.CASES}
    for i, test in enumerate(data["tests"]):
        gate = eligible(data, test)
        meta = {"suite": suite, "testIndex": i}
        if gate["gate"] == "other-version":
            yield {**meta, "status": "other-version"}
            continue
        if gate["gate"] != "candidate" or "single" not in gate["ordinary"]:
            raise ValueError("unreviewed visibility profile")
        case = cases.pop(i)
        plan, script = case.compile()
        for op, (wire, response) in zip(test["operations"], script, strict=True):
            arguments = deepcopy(op["arguments"])
            command = arguments["command"]
            if wire["name"] == "authenticate":
                if not command["user"].startswith("CN="):
                    raise ValueError("expected inert subject")
                command["user"] = "CN=contract"
            if (op["name"] != "runCommand" or op["object"] != "database"
                    or arguments != {"commandName": wire["name"], "command": wire["command"].fields}
                    or op.get("expectError") != ({"isError": True} if not response["ok"] else None)):
                raise ValueError("unexpected visibility program")
        group, = test["expectEvents"]
        if group["client"] != "client":
            raise ValueError("unknown visibility observer")
        events = [e for step in plan.steps for e in step.expect.fields.get("callbacks", [])]
        for raw, actual in zip(group["events"], events, strict=True):
            phase = actual["phase"]
            published = raw["command" + phase.capitalize() + "Event"]
            key = "command" if phase == "started" else "reply"
            prefix = "mongoc_apm_command_" + phase + "_get_"
            if (set(published) != {"commandName", key}
                    or published["commandName"] != actual["calls"][prefix + "command_name"]):
                raise ValueError("unexpected monitored command")
            document = actual["calls"][prefix + key]
            expected = dict(published[key])
            for field, match in published[key].items():
                if match == {"$$exists": True}:
                    if type(document) is not Contains or field not in document.fields:
                        raise ValueError("expected a visible reply field")
                    del expected[field]
            implies(expected, document, plan.name + "." + key)
        yield {**meta, "status": "checked", "assertions": ["commandEvents", "operationStatus"],
               "events": len(events), "history": plan.name}
    if cases:
        raise ValueError("visibility history without published input")


def concern(root):
    suite = "command_monitoring/unified/writeConcernError"
    data = json.loads((root / "src/libmongoc/tests/json" / (suite + ".json")).read_text())
    test, = data["tests"]
    gate = eligible(data, test)
    if gate["gate"] != "candidate" or gate["ordinary"] != ["replicaset"]:
        raise ValueError("unreviewed write concern error topology")
    initial, = data["initialData"]
    client, db, coll = data["createEntities"]
    if (initial != {"collectionName": monitored_concern.COLL, "databaseName": monitored_concern.DB,
                    "documents": [{"_id": 1, "x": 11}]}
            or client != {"client": {"id": "client", "observeEvents": [
                "commandStartedEvent", "commandSucceededEvent", "commandFailedEvent"]}}
            or db != {"database": {"id": "database", "client": "client", "databaseName": monitored_concern.DB}}
            or coll != {"collection": {"id": "collection", "database": "database",
                                      "collectionName": monitored_concern.COLL}}):
        raise ValueError("unknown retry entities")
    setup, insert = test["operations"]
    case, = monitored_concern.CASES
    plan, exchanges = case.compile()
    call, = (s for s in plan.steps if s.command == "insert")
    prior = exchanges[0][1]
    fault = {"configureFailPoint": "failCommand", "mode": {"times": 1}, "data": {
        "failCommands": ["insert"], "errorLabels": prior["errorLabels"],
        "writeConcernError": {"code": prior["writeConcernError"]["code"]}}}
    if (setup != {"name": "failPoint", "object": "testRunner", "arguments": {"client": "client", "failPoint": fault}}
            or insert != {"name": "insertOne", "object": "collection",
                          "arguments": {"document": call.request["document"]}}):
        raise ValueError("unreviewed write concern fault")
    observer, = test["expectEvents"]
    if observer["client"] != "client":
        raise ValueError("unknown retry observer")
    for raw, callback in zip(observer["events"], call.expect.fields["callbacks"], strict=True):
        phase = callback["phase"]
        prefix = "mongoc_apm_command_" + phase + "_get_"
        keys = callback["calls"]
        details = {"commandName": keys[prefix + "command_name"], "databaseName": keys[prefix + "database_name"]}
        field = "command" if phase == "started" else "reply"
        details[field] = keys[prefix + field]
        implies(raw, {"command" + phase.capitalize() + "Event": details}, plan.name)
    return {"suite": suite, "testIndex": 0, "status": "checked", "history": plan.name,
            "events": len(observer["events"]), "assertions": ["commandEvents", "writeConcernError"]}
