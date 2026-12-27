"""Bind extra public CMAP observations to exact sites of an audited source case."""

from dataclasses import dataclass
from functools import cache
import json

from mongo80 import monitor_recovery as recovery, overload, pool_supplement as model, primary_change, runner_cases
from mongo80 import command_logs, fail_points, pool_logs, pool_recovery, replica, server_faults, server_routers


@dataclass(frozen=True)
class Witness:
    primary: str
    # Each source pointer owns a separate shape. No whole-case promotion.
    sites: dict


def operation(offset, subject):
    return {f"/operations/{offset}": {"kind": "success", "subject": subject}}


def group(offset, client, names):
    path = f"/expectEvents/{offset}"
    shape = {path: {"kind": "eventGroups", "subject": client, "channel": "cmap",
                    "count": len(names), "ignoreExtra": False}}
    for i, name in enumerate(names):
        shape[f"{path}/events/{i}"] = {"kind": "events", "subject": name, "channel": "cmap"}
    return shape


def exact(given, required):
    if json.dumps(given, sort_keys=True) != json.dumps(required, sort_keys=True):
        raise ValueError("changed supplemental CMAP evidence")


def runner(plan, data=None):
    from published_runner import idle_pool, inserts
    suite = plan.suite.removeprefix("unified/")
    req = plan.steps[0].request
    if suite == runner_cases.IDLE:
        primary = runner_cases.idle_pool()
        if data is not None:
            idle_pool(data, primary)
        return Witness(primary.name, operation(0, suite))
    primary = runner_cases.inserts(suite, plan.index)
    names = [name for name in req["observe"] if name.startswith("connection")]
    group_index = int(suite == runner_cases.TYPE)
    if data is not None:
        inserts(data, suite, plan.index, primary)
        test = data["tests"][plan.index]
        client, db, col = data["createEntities"]
        exact([client["client"]["observeEvents"], db["database"]["databaseName"],
               col["collection"]["collectionName"], test["operations"][0]["arguments"]],
              [req["observe"], req["database"], req["collection"], {"document": req["document"]}])
        exact(test["expectEvents"][group_index], {"client": "client0", "eventType": "cmap",
                                                 "events": [{name: {}} for name in names]})
    return Witness(primary.name, group(group_index, "client0", names))


def network(plan, data=None):
    import published_recovery as reviewed
    suite = plan.suite.removeprefix(recovery.ROOT)
    checkout = suite in recovery.CHECKOUT
    primary = recovery.checkout(suite) if checkout else recovery.application(suite)
    req = plan.steps[0].request
    if data is not None:
        (reviewed.checkout if checkout else reviewed.application)(data, suite, primary)
        test, create = reviewed.setup(data, suite, 0, primary)
        client = create["arguments"]["entities"][0]["client"]
        exact(req["options"], client["uriOptions"])
        exact(data["initialData"], [{"databaseName": recovery.DATABASE, "collectionName": req["collection"],
                                     "documents": req["initial"]}])
        operations = test["operations"]
        attempt = operations[3 if checkout else 2]["arguments"]
        exact(attempt, {"filter": req["query"]} if "query" in req else {"documents": req["documents"]})
        fault = operations[2 if checkout else 0]["arguments"]["failPoint"]
        commands = ["isMaster", "hello"] if checkout else [req["intercept"]]
        exact(fault["data"], {"failCommands": commands, "appName": req["options"]["appname"], **req["fault"]})
        exact(fault["mode"], "alwaysOn" if checkout else {"times": req["times"]})
        if checkout:
            exact(operations[1]["arguments"]["event"]["serverDescriptionChangedEvent"]["newDescription"],
                  {"type": req["discovery"]})
            exact(operations[3]["expectError"]["errorLabelsContain"], list(model.LABELS))
        elif "recovery" in req:
            write = req["recovery"]
            exact(operations[3 if primary.socket_ms else 5]["arguments"],
                  {"document": write[0]} if primary.socket_ms else {"documents": write})
    if checkout:
        sites = group(0, "client", [])
    elif suite == recovery.POOL:
        sites = {**operation(3, "waitForEvent"), **operation(4, "waitForEvent"),
                 **group(0, "client", [model.CLEAR, model.GIVE])}
    elif primary.socket_ms:
        sites = operation(5, "assertEventCount")
    else:
        sites = {**operation(4, "waitForEvent"), **operation(7, "assertEventCount")}
    return Witness(primary.name, sites)


def retries(plan, data=None):
    import published_overload
    req = plan.steps[0].request
    if data is not None:
        row = published_overload.inputs(data, overload.POOL, 0)
        primary = overload.compile_program(row)
        published_overload.audit(row, primary, data["tests"][0])
        exact(row["fault"], {"configureFailPoint": "failCommand", "mode": "alwaysOn",
                             "data": {"failCommands": [req["intercept"]], **req["fault"]}})
        exact([row["arguments"], row["options"], row["suite"], row["documents"]],
              [{"filter": req["query"]}, req["options"], req["database"], []])
        exact(data["createEntities"][-1]["collection"]["collectionName"], req["collection"])
        exact(primary.name, "driver-overload_checkout")
    return Witness("driver-overload_checkout", group(0, "client", [model.TAKE, model.GIVE] * 3))


def election(plan, data=None):
    import published_primary
    primary = primary_change.history(30)
    if data is not None:
        published_primary.audit(data, primary)
        req = plan.steps[0].request
        ops = [op["arguments"] for op in data["tests"][0]["operations"]]
        exact([ops[0]["entities"][0]["client"]["uriOptions"], ops[1]["documents"], ops[4]["command"],
               ops[5]["command"], ops[6]["timeoutMS"], ops[7]["documents"]],
              [req[k] for k in ("options", "before", "unfreeze", "stepDown", "timeoutMS", "after")])
        exact(data["initialData"], [{"databaseName": req["database"], "collectionName": req["collection"],
                                     "documents": req["initial"]}])
        exact(ops[8], {"client": "client", "count": 0, "event": {model.CLEAR: {}}})
    return Witness(primary.name, operation(8, "assertEventCount"))


def ping(plan, data=None):
    from mongo80 import client_metadata, discovery_logs
    req = plan.steps[0].request
    if plan.suite == model.METADATA_SUITE:
        primary = client_metadata.PUBLISHED.name
        sites = group(0, "client", [model.CREATED])
        if data is not None:
            first, append, second = data["tests"][0]["operations"]
            exact(data["createEntities"][1]["database"]["databaseName"], req["database"])
            exact(append["arguments"], {"driverInfoOptions": req["append"]})
            exact([op["arguments"]["command"] for op in (first, second)], [req["command"]] * 2)
            exact(data["tests"][0]["expectEvents"][0],
                  {"client": "client", "eventType": "cmap", "events": [{model.CREATED: {}}]})
    else:
        primary = discovery_logs.published({"suite": discovery_logs.HANDSHAKE, "testIndex": 0,
                                            "command": req["command"]}).name
        sites = {**operation(2, "waitForEvent"), **operation(3, "waitForEvent")}
        if data is not None:
            create, call, *waits = data["tests"][0]["operations"]
            exact(create["arguments"]["entities"][1]["database"]["databaseName"], req["database"])
            exact(call["arguments"]["command"], req["command"])
            exact([op["arguments"] for op in waits],
                  [{"client": "client", "count": 1, "event": {name: {}}} for name in (model.CREATED, model.READY)])
    return Witness(primary, sites)


def recovery_counts(plan, data=None):
    import published_recovery as reviewed
    suite = plan.suite.removeprefix(recovery.ROOT)
    primary = pool_recovery.source(suite, plan.index)
    wait, final = pool_recovery.SITES[suite, plan.index]
    sites = {}
    if wait is not None:
        sites.update(operation(wait, "waitForEvent"))
    if final is not None:
        sites.update(operation(final, "assertEventCount"))
    if data is not None:
        test, create = reviewed.setup(data, suite, plan.index, primary)
        ops = test["operations"]
        req = plan.steps[0].request
        exact(ops[0], create)
        exact(req["options"], create["arguments"]["entities"][0]["client"]["uriOptions"])
        exact(data["initialData"], [{"databaseName": req["database"], "collectionName": req["collection"],
                                     "documents": []}])
        exact(test["outcome"], [{"databaseName": req["database"], "collectionName": req["collection"],
                                 "documents": plan.steps[0].expect["outcome"]}])
        arg = "document" if primary.intercept else "documents"
        exact(ops[1]["arguments"], {arg: req["before"]})
        if primary.times:
            exact(ops[2], reviewed.fault(primary))
            exact(ops[2]["arguments"]["failPoint"], req["install"])
        if "workers" in req:
            workers = [op["arguments"]["operation"] for op in ops if op["name"] == "runOnThread"]
            exact([w["arguments"] for w in workers or [ops[3]]], req["workers"])
        if wait is not None:
            exact(ops[wait - 1], reviewed.count_event(reviewed.UNKNOWN, 1, wait=True))
            exact(ops[wait], reviewed.count_event(reviewed.CLEAR, 1, wait=True))
            after = wait + 1
        else:
            after = final - 2
            exact(ops[after - 1], {"name": "wait", "object": "testRunner", "arguments": {"ms": req["intervalMS"]}})
        exact(ops[after]["arguments"], {arg: req["after"]})
        if final is not None:
            exact(ops[final], reviewed.count_event(reviewed.CLEAR, int(wait is not None)))
    return Witness(primary.name, sites)


def log_identifiers(plan, data=None):
    step, = plan.steps
    req = step.request
    topology = req["component"] == "topology"
    messages = step.expect["messages"]
    if topology:
        name = plan.suite.split("-")[-1]
        primary = pool_logs.primary(name, plan.index == 2)
        if data is not None:
            import published_topology
            test = published_topology.logging_setup(data, name, plan.index)
            published_topology.verify_logs(test, primary)
            ops = test["operations"]
            client = ops[0]["arguments"]["entities"][0]["client"]
            exact(client.get("uriOptions", {}), req["options"])
            if "install" in req:
                exact(ops[1]["arguments"], {"client": "setupClient", "failPoint": req["install"]})
            wait, = [op for op in ops if op["name"] == "waitForEvent"]
            exact(wait["arguments"], {"client": "client", "event": {
                "serverHeartbeat" + req["phase"].capitalize() + "Event": {}}, "count": req["count"]})
            group, = test["expectLogMessages"]
            exact([m["data"]["message"] for m in group["ignoreMessages"]], req["ignore"])
            exact([m["data"]["message"] for m in group["messages"]], [m.fields["message"] for m in messages])
            exact(len(messages), req["prefix"])
    else:
        find = "filter" in req
        args = {"filter": req["filter"]} if find else {"commandName": "ping", "command": req["command"]}
        vector = {"suite": command_logs.COMMAND, "testIndex": plan.index, "documents": req["initial"],
                  "operations": [{"name": "find" if find else "runCommand", "arguments": args}]}
        primary = command_logs.published(vector)
        if data is not None:
            import published_logs
            exact(data["initialData"], [{"databaseName": req["database"], "collectionName": req["collection"],
                                         "documents": req["initial"]}])
            exact(vector, published_logs.inputs(data, command_logs.COMMAND, plan.index))
            group, = data["tests"][plan.index]["expectLogMessages"]
            for raw, pattern in zip(group["messages"], messages, strict=True):
                exact(raw["data"], {**pattern.fields, "driverConnectionId": {"$$type": ["int", "long"]}})
    path = "/expectLogMessages/0"
    sites = {path: {"kind": "expectLogMessages", "subject": "client", "count": len(messages),
                    "ignoreExtra": topology}}
    for i, message in enumerate(messages):
        if "driverConnectionId" in message.fields:
            sites[f"{path}/messages/{i}"] = {"kind": "messages", "subject": req["component"]}
    return Witness(primary.name, sites)


def registered():
    plans = model.histories() + pool_recovery.installed() + pool_logs.installed()
    result = {(p.suite + ".json", p.index): p for p in plans}
    if len(result) != len(plans) or len({p.name for p in plans}) != len(plans):
        raise ValueError("duplicate supplemental CMAP program")
    return result


def describe(plan, row, data=None):
    audit = {model.RETURN: retries, model.ELECTION: election, model.SUBSCRIBE: runner, model.IDLE: runner,
             model.OPEN: ping, model.METADATA: ping}
    audit.update(dict.fromkeys(pool_recovery.RULES, recovery_counts))
    audit.update(dict.fromkeys(pool_logs.RULES, log_identifiers))
    witness = audit.get(plan.steps[0].rules[0], network)(plan, data)
    if (row.get("history") != witness.primary or row["gate"] != "candidate" or not row.get("checked")
            or (row["suite"], row["testIndex"]) != (plan.suite + ".json", plan.index)):
        raise ValueError("missing primary CMAP source witness")
    paths = {f"/tests/{plan.index}{key}": shape for key, shape in witness.sites.items()}
    return {"history": plan.name, "paths": list(paths)}, paths


def validate(row, program, deployed, peers):
    if program is None:
        if "poolObserver" in row:
            raise ValueError("unregistered supplemental CMAP history")
        return
    binding, _ = describe(program, row)
    exact(row.get("poolObserver"), binding)
    topology = {"standalone": "single", "replica": "replicaset", "voters": "replicaset",
                replica.ROUTER: "sharded", server_routers.PROFILE: "sharded",
                fail_points.PROFILE: "single", server_faults.PROFILE: "replicaset"}
    if (deployed.get(program.name) != program.profile or program.name in peers
            or topology[program.profile] not in row["ordinary"]):
        raise ValueError("invalid supplemental CMAP deployment")


@cache
def _site_registry():
    return registered()


def selected(row):
    program = _site_registry().get((row["suite"], row["testIndex"]))
    if program is None:
        raise ValueError("unregistered supplemental CMAP source")
    binding, shapes = describe(program, row)
    exact(row["poolObserver"], binding)
    return shapes
