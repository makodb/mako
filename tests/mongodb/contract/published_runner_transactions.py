"""Published transaction state and catalog visibility observed by a second client."""

from examples import implies, require_success
from mongo80 import runner_transactions as model
from mongo80.terms import Bag, Long, Ref
from published_runner import series
from unified import eligible


SUITE = "poc-transactions"
DB = "transaction-tests"
SESSION = "session0"
BEGIN = {"name": "startTransaction", "object": SESSION}
COMMIT = {"name": "commitTransaction", "object": SESSION}


def invalid(plan, test):
    _, _, _, start, reject, state, active, abort, _ = plan.steps
    for step in (start, state, active, abort):
        require_success(step)
    result = reject.expect.fields
    if (not reject.request["useSession"] or result["success"] or result["events"]
            or not result["error"].fields["invalidArgument"] or result["error"].fields["domain"] != "command"
            or state.request["api"] != "mongoc_client_session_get_transaction_state"
            or state.expect.fields["state"] != model.State.STARTING.value
            or not active.expect.fields["inTransaction"] or abort.expect.fields["events"]):
        raise ValueError("client error changed a starting transaction")
    update = {"name": "updateOne", "object": "collection0", "expectError": {"isClientError": True},
              "arguments": {"session": SESSION, "filter": reject.request["filter"], "update": reject.request["update"]}}
    state_op = {"name": "assertSessionTransactionState", "object": "testRunner",
                "arguments": {"session": SESSION, "state": "starting"}}
    if test["operations"] != [BEGIN, update, state_op] or "expectEvents" in test:
        raise ValueError("unverified local validation program")
    return ["startTransaction", "clientValidation", "assertSessionTransactionState"]


def inspect(step, index, visible, name):
    require_success(step)
    if (step.request.get("clientSlot") != 1 or step.request.get("useSession") or step.request["collection"] != name):
        raise ValueError("catalog observation used the transaction client")
    args = {"databaseName": DB, "collectionName": "test"}
    if index:
        rows = step.expect.fields["rows"]
        if step.command != "listIndexes" or (visible and (
                type(rows) is not Bag or model.INDEX not in [r.fields for r in rows.members])) or (not visible and rows):
            raise ValueError("unverified index visibility")
        args["indexName"] = model.INDEX["name"]
    elif step.command != "listCollections" or step.expect.fields["exists"] != visible:
        raise ValueError("unverified collection visibility")
    op = "assert" + ("Index" if index else "Collection") + ("Exists" if visible else "NotExists")
    return {"name": op, "object": "testRunner", "arguments": args}


def catalog(plan, test, index):
    observer, seed, _, identity, drop, start, create, before, commit, after, _ = plan.steps
    for step in plan.steps:
        require_success(step)
    name = create.request["collection"]
    if (observer.request != {"api": "mongoc_client_new", "clientSlot": 1} or seed.request.get("clientSlot") != 1
            or seed.request["command"] != {"create": name} or drop.request["collection"] != name
            or not create.request["useSession"] or start.request["api"] != "mongoc_client_session_start_transaction"):
        raise ValueError("wrong catalog setup or session")
    if index:
        item, = create.request["models"]
        args = {"keys": item["keys"], **item["options"], "session": SESSION}
        op = {"name": "createIndex", "object": "collection0", "arguments": args}
    else:
        op = {"name": "createCollection", "object": "database0", "arguments": {"session": SESSION, "collection": "test"}}
    remove = {"name": "dropCollection", "object": "database0", "arguments": {"collection": "test"}}
    ops = [remove, BEGIN, op, inspect(before, index, False, name), COMMIT, inspect(after, index, True, name)]
    if test["operations"] != ops:
        raise ValueError("changed catalog operations")
    session = identity.expect.fields["lsid"]["id"]
    observed = []
    for step in (drop, create, commit):
        event, = step.expect.fields["events"]
        command = {step.command: 1 if step == commit else "test", "writeConcern": {"$$exists": False}}
        if step != drop:
            command.update(lsid={"$$sessionLsid": SESSION}, txnNumber=1, autocommit=False,
                           startTransaction=True if step == create else {"$$exists": False})
        if step == create and index:
            command["indexes"] = [model.INDEX]
        pattern = dict(command)
        if step != commit:
            pattern[step.command] = name
        if step != drop:
            if (event["command"].fields["lsid"] != {"id": Ref(session.name)}
                    or type(event["command"].fields["txnNumber"]) is not Long):
                raise ValueError("unbound catalog transaction")
            del pattern["lsid"]
        implies(pattern, event["command"], step.command)
        if (event["database"] != ("admin" if step == commit else "contract")
                or event["name"] != step.command or "clientSlot" in step.request):
            raise ValueError("wrong catalog command origin")
        observed.append({"commandStartedEvent": {"commandName": step.command, "command": command,
                                                  "databaseName": "admin" if step == commit else DB}})
    if test["expectEvents"] != [{"client": "client0", "events": observed}]:
        raise ValueError("changed catalog event group")
    return [*[s["name"] for s in ops], "commandEvents"]


def extract(root):
    data = series(SUITE, root)
    if data["createEntities"] != [
            {"client": {"id": "client0", "observeEvents": ["commandStartedEvent"]}},
            {"database": {"id": "database0", "client": "client0", "databaseName": DB}},
            {"collection": {"id": "collection0", "database": "database0", "collectionName": "test"}},
            {"session": {"id": SESSION, "client": "client0"}}] or data["initialData"] != [
                {"collectionName": "test", "databaseName": DB, "documents": []}]:
        raise ValueError("unreviewed catalog actors or seed")
    for i, (test, plan) in enumerate(zip(data["tests"], model.histories()[:3], strict=True)):
        gate = eligible(data, test)
        if (gate["gate"] != "candidate" or "replicaset" not in gate["ordinary"]
                or set(test) - {"description", "operations", "expectEvents", "runOnRequirements"}):
            raise ValueError("unexpected catalog conditions")
        checked = invalid(plan, test) if i == 0 else catalog(plan, test, i == 2)
        yield {"suite": "unified/" + SUITE, "testIndex": i, "history": plan.name,
               "status": "checked", "assertions": checked}
