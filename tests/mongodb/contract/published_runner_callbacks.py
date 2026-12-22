"""Audit each level of the published withTransaction option examples."""

from examples import require_success
from mongo80 import callback_client, runner_callbacks as model
from mongo80.terms import check
from published_commits import audit_events
from published_runner import series
from unified import eligible


SUITE = "poc-transactions-convenient-api"
DB = "transaction-tests"
OPTIONS = {"readConcern": {"level": "majority"}, "writeConcern": {"w": 1}}


def entities():
    actors = []
    for suffix in ("0", "1"):
        client = {"id": "client" + suffix, "useMultipleMongoses": True, "observeEvents": ["commandStartedEvent"]}
        if suffix == "1":
            client["uriOptions"] = {"readConcernLevel": "local", "w": 1}
        actors.append({"client": client})
    for suffix in ("0", "1"):
        actors.append({"database": {"id": "database" + suffix, "client": "client" + suffix, "databaseName": DB}})
    for suffix in ("0", "1"):
        actors.append({"collection": {"id": "collection" + suffix, "database": "database" + suffix,
                                      "collectionName": "test"}})
    for suffix in ("0", "1", "2"):
        session = {"id": "session" + suffix, "client": "client" + ("1" if suffix == "1" else "0")}
        if suffix == "2":
            session["sessionOptions"] = {"defaultTransactionOptions": OPTIONS}
        actors.append({"session": session})
    return actors


def audit(plan, source, test, origin):
    owner = {"client": "session1", "session": "session2"}.get(origin, "session0")
    suffix = "1" if plan.client_defaults else "0"
    callback, = (s for s in plan.steps if s.request["api"] == callback_client.API)
    require_success(callback)
    fields = callback.expect.fields
    request = callback.request
    if (fields["attempts"] != 1 or not fields["sessionMatches"] or request["actions"] != ["return"]
            or not request["inspectInsert"] or plan.client_defaults != (origin == "client")
            or ("level" in request or "w" in request) != (origin == "call")
            or any("sessionSlot" in s.request for s in plan.steps) != (origin == "session")):
        raise ValueError("unverified callback options or nested call")
    doc, = fields["events"][0]["command"].fields["documents"]
    reply = fields["insertReply"].fields
    if reply != {"insertedCount": 1, "insertedId": doc["_id"]}:
        raise ValueError("unverified insert result")
    nested = {"name": "insertOne", "object": "collection" + suffix, "arguments": {"session": owner, "document": doc},
              "expectResult": {"$$unsetOrMatches": {"insertedId": {"$$unsetOrMatches": reply["insertedId"]}}}}
    args = {"callback": [nested]}
    if origin == "call":
        args.update(readConcern={"level": request["level"]}, writeConcern={"w": request["w"]})
    if test["operations"] != [{"name": "withTransaction", "object": owner, "arguments": args}]:
        raise ValueError("changed callback operation")
    events = audit_events(owner, source, test, plan, [callback], client="client" + suffix)
    final = plan.steps[-1]
    require_success(final)
    if final.request["collection"] != request["collection"] or final.request["filter"]:
        raise ValueError("wrong transaction readback")
    check([{**source, "documents": final.expect.fields["rows"]}], test["outcome"], {}, "callback state")
    return ["callbackStatus", "insertResult", *events, "finalDocuments"]


def extract(root):
    data = series(SUITE, root)
    source, = data["initialData"]
    if data["createEntities"] != entities() or source != {"databaseName": DB, "collectionName": "test", "documents": []}:
        raise ValueError("unexpected transaction options or fixture")
    for i, (test, origin) in enumerate(zip(data["tests"], model.ORIGINS, strict=True)):
        gate = eligible(data, test)
        if (gate["gate"] != "candidate" or "replicaset" not in gate["ordinary"]
                or set(test) != {"description", "operations", "expectEvents", "outcome"}):
            raise ValueError("unreviewed transaction callback conditions")
        plan = model.history(origin)
        yield {"suite": "unified/" + SUITE, "testIndex": i, "history": plan.name,
               "status": "checked", "assertions": audit(plan, source, test, origin)}
