"""Verify the selected public command events of the C monitoring suites."""

from copy import deepcopy
import json

from examples import implies
from mongo80 import monitored_reads
from mongo80.terms import Bind, Contains, Kind, Ref
from unified import eligible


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
