"""Check each published session operation and the exact lsid relationships."""

from examples import require_success
from mongo80 import runner_sessions as model
from mongo80.terms import Bind, Kind, Long, Ref, check
from published_runner import series
from unified import eligible


SUITE = "poc-sessions"
DB = "session-tests"
OWNER = {"$$sessionLsid": "session0"}
DOCUMENT = {"$$type": "object"}


def assertion(name):
    args = {"session": "session0"} if name.startswith("assertSession") else {"client": "client0"}
    return {"name": name, "object": "testRunner", "arguments": args}


def audit(plan, test):
    seed, start, identify, *body, final = plan.steps
    for step in plan.steps:
        require_success(step)
    if (seed.request["document"] != {"_id": 1} or start.request["api"] != "mongoc_client_start_session"
            or identify.request["api"] != "mongoc_client_session_get_lsid"
            or len({s.request["collection"] for s in plan.steps if "collection" in s.request}) != 1):
        raise ValueError("unverified session setup")
    bound = identify.expect.fields["lsid"]["id"]
    if type(bound) is not Bind or bound.kind is not Kind.UUID4:
        raise ValueError("unverified explicit session id")
    owner = Ref(bound.name)
    interrupted = any(s.request.get("interruptSession") for s in body)
    ops, events, checked = [], [], []
    if interrupted:
        fault = {"configureFailPoint": "failCommand", "mode": {"times": 1},
                 "data": {"failCommands": ["insert"], "closeConnection": True}}
        ops.append({"name": "failPoint", "object": "testRunner", "arguments": {"client": "client0", "failPoint": fault}})
        checked.append("faultPlacement")
    previous = None
    ended = False
    count = 0
    for step in body:
        fields, req = step.expect.fields, step.request
        if req["api"] == "mongoc_client_session_get_dirty":
            if ended or fields["events"]:
                raise ValueError("invalid dirty-bit observation")
            name = "assertSessionDirty" if fields["value"] else "assertSessionNotDirty"
            ops.append(assertion(name))
            checked.append(name)
            continue
        if req["api"] == "mongoc_client_session_destroy":
            if ended or fields["events"]:
                raise ValueError("unexpected session disposal")
            ended = True
            if previous == owner:
                ops.append({"name": "endSession", "object": "session0"})
                checked.append("endSession")
            continue
        if step.command == "insert":
            count += 1
            explicit = req.get("useSession", False)
            document = req["document"]
            args = {"document": document}
            if explicit:
                args["session"] = "session0"
            reply = fields["reply"].fields
            if ended or reply != {"insertedId": document["_id"], "insertedCount": 1}:
                raise ValueError("unverified insert result")
            result = {"$$unsetOrMatches": {"insertedId": {"$$unsetOrMatches": reply["insertedId"]}}}
            ops.append({"name": "insertOne", "object": "collection0", "arguments": args, "expectResult": result})
            checked.append("insertOne")
            retry = req.get("interruptSession", False)
            if (retry and (count != 1 or fields.get("interruptedCommand") != "insert")
                    or len(fields["events"]) != 1 + int(retry)):
                raise ValueError("incorrect retry placement")
            for event in fields["events"]:
                cmd = event["command"].fields
                identity = cmd["lsid"]["id"]
                if (cmd["insert"] != req["collection"] or cmd["documents"] != [document] or cmd["ordered"] is not True
                        or type(cmd["txnNumber"]) is not Long or cmd["txnNumber"] != count
                        or (identity != owner if explicit else identity != Bind("implicitLease", Kind.UUID4, fresh=True))):
                    raise ValueError("changed write, session or number")
                previous = Ref(identity.name)
                command = {"insert": "test", "documents": [document], "ordered": True, "lsid": OWNER if explicit else DOCUMENT}
                if interrupted:
                    command["txnNumber"] = count
                events.append({"commandStartedEvent": {"commandName": "insert", "databaseName": DB, "command": command}})
            continue
        event, = fields["events"]
        cmd = event["command"].fields
        current = cmd["lsid"]["id"]
        if (step.command != "find" or req.get("useSession") or cmd["find"] != req["collection"]
                or cmd["filter"] != req["filter"] or not previous or (previous == owner) != ended):
            raise ValueError("invalid implicit read after insert")
        if interrupted:
            if type(current) is not Bind or not current.fresh or current.kind is not Kind.UUID4:
                raise ValueError("dirty lease must be discarded")
            name = "assertDifferentLsidOnLastTwoCommands"
        else:
            if current != previous:
                raise ValueError("clean lease must be reused")
            name = "assertSameLsidOnLastTwoCommands"
        ops.append({"name": "find", "object": "collection0", "arguments": {"filter": req["filter"]},
                    "expectResult": fields["rows"]})
        ops.append(assertion(name))
        checked.extend(("find", name))
        command = {"find": "test", "filter": req["filter"], "lsid": OWNER if current == owner else DOCUMENT}
        events.append({"commandStartedEvent": {"commandName": "find", "databaseName": DB, "command": command}})
    if (not ended or ops != test["operations"] or test["expectEvents"] != [{"client": "client0", "events": events}]
            or final.request["filter"] or final.request["opts"] != {"sort": {"_id": 1}}):
        raise ValueError("unexpected published session schedule")
    check([{"databaseName": DB, "collectionName": "test", "documents": final.expect.fields["rows"]}],
          test["outcome"], {}, "session outcome")
    return list(dict.fromkeys([*checked, "commandEvents", "finalDocuments"]))


def extract(root):
    data = series(SUITE, root)
    entities = [{"client": {"id": "client0", "useMultipleMongoses": False, "observeEvents": ["commandStartedEvent"]}},
                {"database": {"id": "database0", "client": "client0", "databaseName": DB}},
                {"collection": {"id": "collection0", "database": "database0", "collectionName": "test"}},
                {"session": {"id": "session0", "client": "client0"}}]
    if data["createEntities"] != entities or data["initialData"] != [
            {"collectionName": "test", "databaseName": DB, "documents": [{"_id": 1}]}]:
        raise ValueError("unrecognized session fixture")
    for i, test in enumerate(data["tests"]):
        gate = eligible(data, test)
        if (gate["gate"] != "candidate" or "replicaset" not in gate["ordinary"]
                or set(test) - {"description", "operations", "expectEvents", "outcome", "runOnRequirements"}):
            raise ValueError("unsupported runner session conditions")
        plan = model.program(i)
        yield {"suite": "unified/" + SUITE, "testIndex": i, "history": plan.name,
               "status": "checked", "assertions": audit(plan, test)}
