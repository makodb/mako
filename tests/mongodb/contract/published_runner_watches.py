"""Verify scope, inserted identities, event order and both resume boundaries."""

from examples import require_success
from mongo80 import runner_watches as model, watch_resume
from mongo80.terms import Bind, Kind, Ref
from published_runner import series
from unified import eligible


SUITE = "poc-change-streams"
DB = "change-stream-tests"
SOURCES = ((DB, "test"), (DB, "test2"), (DB + "-2", "test"))


def fixture(data):
    client = {"id": "client0", "useMultipleMongoses": False, "observeEvents": ["commandStartedEvent"],
              "ignoreCommandMonitoringEvents": ["getMore", "killCursors"]}
    actors = [{"client": client}, {"database": {"id": "database0", "client": "client0", "databaseName": DB}},
              {"collection": {"id": "collection0", "database": "database0", "collectionName": "test"}},
              {"client": {"id": "client1", "useMultipleMongoses": False}}]
    for i, name in enumerate((DB, DB + "-2"), 1):
        actors.append({"database": {"id": "database" + str(i), "client": "client1", "databaseName": name}})
    for i, (db, coll) in enumerate(SOURCES, 1):
        actors.append({"collection": {"id": "collection" + str(i), "collectionName": coll,
                                      "database": "database1" if db == DB else "database2"}})
    if data["createEntities"] != actors or data["initialData"] != [
            {"databaseName": db, "collectionName": coll, "documents": []} for db, coll in SOURCES]:
        raise ValueError("unexpected watch actors or initial data")


def starts(opened, final, collection, resume):
    initial, = opened.expect.fields["events"]
    entries = [initial]
    batches = opened.expect.fields["batches"]
    if resume:
        attempts = final.expect.fields["reopens"]
        entries += [a["events"][-1] for a in attempts]
        batches = [*batches, *(a["batch"] for a in attempts)]
    if len(entries) != (3 if resume else 1):
        raise ValueError("incorrect watch openings")
    events = []
    for index, event in enumerate(entries):
        cmd = event["command"].fields
        stage = {} if resume else {"allChangesForCluster": True}
        published = {**stage, "fullDocument": {"$$unsetOrMatches": "default"}}
        if index:
            token = batches[index - 1]["postBatchResumeToken"]
            position = cmd["pipeline"][0]["$changeStream"]["resumeAfter"]
            if (type(token) is not Bind or token.kind is not Kind.TOKEN
                    or type(position) is not Ref or position.name != token.name):
                raise ValueError("watch did not use latest cached token")
            stage["resumeAfter"] = position
            published["resumeAfter"] = {"$$exists": True}
        if (event["name"] != "aggregate" or event["database"] != ("contract" if resume else "admin")
                or cmd["aggregate"] != (collection if resume else 1)
                or cmd["cursor"] != ({"batchSize": 1} if resume else {})
                or cmd["pipeline"] != [{"$changeStream": stage}]):
            raise ValueError("unverified watch opening")
        command = {"aggregate": "test" if resume else 1, "cursor": cmd["cursor"], "pipeline": [{"$changeStream": published}]}
        events.append({"commandStartedEvent": {"command": command, "commandName": "aggregate",
                                                "databaseName": DB if resume else "admin"}})
    return [{"client": "client0", "events": events}]


def audit(test, i, plan, offsets):
    row = model.inputs(i)
    opened, *calls = [plan.steps[n] for n in offsets]
    for step in (opened, *calls):
        require_success(step)
    seeds = [s.request for s in plan.steps[:offsets[0]] if s.command == "create"]
    coll = seeds[0]["collection"]
    targets = [("contract", coll), ("contract", coll + "_other"), ("contract_other", coll)]
    if [(s.get("database", "contract"), s["command"]["create"]) for s in seeds] != targets:
        raise ValueError("unverified watch namespaces")
    checked = ["operationStatus", "resultFields", "startedFields"]
    operations = []
    if i:
        actions = watch_resume.series_actions(row["fault"])
        if (calls[3].request["watchFault"] != actions or calls[-1].expect.fields["watchApplied"] != actions
                or not all(s.request["watchSeries"] for s in calls[3:])):
            raise ValueError("unverified consecutive faults")
        operations.append({"name": "failPoint", "object": "testRunner",
                           "arguments": {"client": "client0", "failPoint": row["fault"]}})
        checked.append("getMoreFault")
    head = row["steps"][0]
    operations.append({"name": "createChangeStream", "object": head["actor"], "arguments": head["arguments"],
                       "saveResultAsEntity": "changeStream0"})
    results = []
    for sent, read in zip(calls[:3], calls[3:], strict=True):
        request = sent.request
        index = targets.index((request["database"], request["collection"]))
        db, collection = SOURCES[index]
        result = read.expect.fields["event"].fields
        inserted = sent.expect.fields["events"][0]["command"].fields["documents"][0]["_id"]
        identity = result["fullDocument"]["_id"]
        if (request["clientSlot"] != 1 or type(inserted) is not Bind or inserted.kind is not Kind.OBJECT_ID
                or identity != Ref(inserted.name, inserted.kind) or result["documentKey"] != {"_id": identity}
                or result["ns"] != {"db": request["database"], "coll": request["collection"]}
                or result["fullDocument"] != {"_id": identity, **request["document"]}):
            raise ValueError("unverified event identity or order")
        operations.append({"name": "insertOne", "object": "collection" + str(index + 1),
                           "arguments": {"document": request["document"]}})
        expected = {"operationType": result["operationType"], "ns": {"db": db, "coll": collection},
                    "fullDocument": {"_id": {"$$type": "objectId"}, **request["document"]}}
        results.append({"name": "iterateUntilDocumentOrError", "object": "changeStream0", "expectResult": expected})
    if test["operations"] != operations + results or test["expectEvents"] != starts(opened, calls[-1], coll, bool(i)):
        raise ValueError("runner watch operations or expectations changed")
    return checked


def extract(root):
    data = series(SUITE, root)
    fixture(data)
    for i, test in enumerate(data["tests"]):
        gate = eligible(data, test)
        if (gate["gate"] != "candidate" or gate["ordinary"] != ["replicaset"]
                or set(test) != {"description", "operations", "runOnRequirements", "expectEvents"}):
            raise ValueError("unexpected runner watch gates")
        plan, offsets = model.program(i)
        yield {"suite": "unified/" + SUITE, "testIndex": i, "status": "checked", "history": plan.name,
               "assertions": audit(test, i, plan, offsets)}
