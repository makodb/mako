"""Audit SDAM fault boundaries, operation input and independent recovery readback."""

import json

from examples import asserted
from mongo80 import monitor_recovery as model
from mongo80.terms import DifferentFrom, ElapsedMillis, Kind, Ref
from unified import eligible


def setup(data, suite, index, plan):
    test = data["tests"][index]
    gate = eligible(data, test)
    group = {"client": {"id": "setupClient", "useMultipleMongoses": False}}
    collection = "find-network-error" if suite == model.POOL else suite
    if plan.checkout:
        collection = "backpressure-network-timeout-error" if plan.socket_ms else "backpressure-network-error-fail"
    docs = plan.steps[0].request.get("documents", [])
    initial = {"collectionName": collection, "databaseName": model.DATABASE, "documents": docs}
    keys = {"description", "operations", "expectEvents"}
    if suite in model.PAIRS or suite in (model.CANCEL_SUITE, model.QUEUE_SUITE):
        keys.remove("expectEvents")
    if suite != model.POOL and not plan.checkout:
        keys.add("outcome")
    topology = "replicaset" if plan.profile == "replica" else "single"
    if (set(data) != {"description", "runOnRequirements", "schemaVersion", "createEntities", "initialData", "tests"}
            or data["createEntities"] != [group] or data["initialData"] != [initial]
            or gate["gate"] != "candidate" or topology not in gate["ordinary"]
            or set(test) != keys):
        raise ValueError("unreviewed standalone monitor example")
    client = {"id": "client", "uriOptions": model.uri(plan.application, plan.connect_ms, plan.heartbeat_ms),
              "observeEvents": ["commandStartedEvent", "serverDescriptionChangedEvent", "poolClearedEvent"]}
    if index != 2:
        client["useMultipleMongoses"] = False
    if suite == model.COMMAND and index == 0:
        client["observeEvents"].append(client["observeEvents"].pop(0))
    if plan.intercept:
        options = {"appname": plan.application, "retryWrites": plan.retry_writes}
        if plan.intercept == "find":
            options["retryReads"] = plan.retry_reads
        if plan.socket_ms:
            options["socketTimeoutMS"] = plan.socket_ms
        client["uriOptions"] = options
        if suite in model.PAIRS or suite == model.CANCEL_SUITE:
            options["heartbeatFrequencyMS"] = plan.heartbeat_ms
            client["observeEvents"] = ["serverDescriptionChangedEvent", "poolClearedEvent"]
        if suite == model.QUEUE_SUITE:
            options["maxPoolSize"] = 1
            client["observeEvents"] = ["serverDescriptionChangedEvent", "poolClearedEvent"]
        if suite == model.CANCEL_SUITE:
            options["serverSelectionTimeoutMS"] = 5000
        if suite == model.POOL:
            client["observeEvents"] = ["poolClearedEvent", "connectionCheckedInEvent"]
    if plan.checkout:
        options = {"retryWrites": plan.retry_writes, "appname": plan.application,
                   "heartbeatFrequencyMS": plan.heartbeat_ms, "serverMonitoringMode": "poll"}
        if plan.socket_ms:
            options.update(socketTimeoutMS=plan.socket_ms, connectTimeoutMS=plan.connect_ms)
        client["observeEvents"] = ["serverDescriptionChangedEvent", "poolClearedEvent"]
        client["uriOptions"] = options
    db = {"id": "database", "client": "client", "databaseName": model.DATABASE}
    coll = {"id": "collection", "database": "database", "collectionName": collection}
    entities = [{"client": client}, {"database": db}, {"collection": coll}]
    create = {"name": "createEntities", "object": "testRunner", "arguments": {"entities": entities}}
    return test, create


def fault(plan):
    commands = [plan.intercept] if plan.intercept else ["hello", "isMaster"]
    settings = {"configureFailPoint": "failCommand", "mode": {"times": plan.times},
                "data": {"failCommands": commands, "appName": plan.application, **dict(plan.action)}}
    if plan.checkout:
        settings["data"]["failCommands"] = ["isMaster", "hello"]
        settings["mode"] = "alwaysOn"
    if plan.cancel_check:
        del settings["data"]["appName"]
    return {"name": "failPoint", "object": "testRunner", "arguments": {"client": "setupClient", "failPoint": settings}}


def count_event(event, count, *, wait=False):
    return {"name": "waitForEvent" if wait else "assertEventCount", "object": "testRunner",
            "arguments": {"client": "client", "event": event, "count": count}}


UNKNOWN = {"serverDescriptionChangedEvent": {"newDescription": {"type": "Unknown"}}}
CLEAR = {"poolClearedEvent": {}}


def write(call):
    if not call.expect.fields["success"]:
        raise ValueError("expected successful recovery write")
    return {"name": "insertMany", "object": "collection", "arguments": {"documents": call.request["documents"]}}


def check_outcome(test, suite, plan):
    first, last = plan.steps[0], plan.steps[-1]
    private = first.request["collection"]
    if ((not plan.intercept and first.request["command"] != {"create": private})
            or any(s.request.get("collection", private) != private for s in plan.steps)):
        raise ValueError("wrong recovery collection")
    group, = test["expectEvents"]
    if group != {"client": "client", "eventType": "command", "events": group["events"]}:
        raise ValueError("unexpected monitor event scope")
    events = [e for s in plan.steps[1:-1] for e in s.expect.fields["events"]]
    for example, event in zip(group["events"], events, strict=True):
        expected = example["commandStartedEvent"]
        command = event["name"]
        if (example != {"commandStartedEvent": {"command": expected["command"], "commandName": event["name"],
                                                "databaseName": event["database"]}}
                or expected["command"][command] != suite):
            raise ValueError("unexpected monitored command")
        asserted({**expected["command"], command: private}, event["command"], command, root=True)
    expected = {"collectionName": suite, "databaseName": last.request["database"], "documents": last.expect.fields["rows"]}
    if test["outcome"] != [expected]:
        raise ValueError("incomplete recovery outcome")


def audit(data, suite, index, plan):
    test, create = setup(data, suite, index, plan)
    activation, *writes, snapshot = plan.steps[4:-2]
    observations = snapshot.expect.fields
    checks = ["createEntities", "insertMany", "commandEvents", "readback"]
    if plan.times:
        single, = writes
        expected = [fault(plan), create, count_event(UNKNOWN, 1, wait=True), write(single)]
        if (activation.request["waitFor"] != "unknown" or activation.request["count"] != 1
                or activation.expect.fields["descriptions"].some != {"type": "Unknown"}
                or observations["descriptions"].some != {"type": "Standalone"}
                or len(observations["greetingFaults"]) != plan.times):
            raise ValueError("invalid initial failure and recovery")
        checks += ["faultPlacement", "waitForEvent"]
    else:
        first, second = writes
        delay = first.request["observeIntervalMS"]
        expected = [create, write(first), {"name": "wait", "object": "testRunner", "arguments": {"ms": delay}},
                    write(second), count_event(UNKNOWN, observations["unknownCount"]), count_event(CLEAR, 0)]
        if (first.expect.fields["elapsedMS"] != ElapsedMillis(delay)
                or len({x.name for x in observations["writeConnections"]}) != 1):
            raise ValueError("monitor interval or connection identity unobserved")
        checks += ["wait", "unknownCount"]
    if expected != test["operations"]:
        raise ValueError("unexpected recovery operations")
    check_outcome(test, suite, plan)
    return checks + pool_sites(expected)


def pool_sites(operations):
    """Record exactly which event assertions refer to a CMAP pool clear."""
    sites = ["poolClearAt" + str(i) for i, op in enumerate(operations)
             if op["arguments"].get("event") == CLEAR]
    return ["socketIdentity", *sites] if sites else []


def established(data, suite, index, plan):
    test, create = setup(data, suite, index, plan)
    first, second = (step for step in plan.steps if step.command == "insert")
    snapshot = plan.steps[-3].expect.fields
    expected = [create, write(first), fault(plan)]
    checks = ["createEntities", "insertMany", "commandEvents", "readback", "faultPlacement"]
    original, final = snapshot["writeConnections"]
    if suite == model.UNLIMITED:
        delay = first.request["observeIntervalMS"]
        expected += [{"name": "wait", "object": "testRunner", "arguments": {"ms": delay}}, write(second),
                     count_event(UNKNOWN, snapshot["unknownCount"]), count_event(CLEAR, 0)]
        if (original.name != final.name or first.expect.fields["elapsedMS"] != ElapsedMillis(delay)
                or snapshot["greetingFaults"].minimum != 1 or plan.connect_ms != 0):
            raise ValueError("invalid zero-timeout schedule")
        checks += ["wait", "unknownCount"]
    else:
        wait = plan.steps[7]
        if (wait.request["waitFor"] != "unknown" or wait.request["count"] != 1
                or wait.expect.fields["descriptions"].some != {"type": "Unknown"}
                or original.name == final.name or not final.fresh or len(snapshot["greetingFaults"]) != plan.times):
            raise ValueError("missing recovery barrier or replacement connection")
        expected += [count_event(UNKNOWN, 1, wait=True), count_event(CLEAR, 1, wait=True), write(second)]
        checks.append("waitForEvent")
        if suite == model.COMMAND:
            expected += [count_event(UNKNOWN, snapshot["unknownCount"]), count_event(CLEAR, 1)]
            checks.append("unknownCount")
    if not plan.after_insert or test["operations"] != expected:
        raise ValueError("wrong established-monitor inputs")
    check_outcome(test, suite, plan)
    return checks + pool_sites(expected)


def application(data, suite, plan):
    test, create = setup(data, suite, 0, plan)
    first = plan.steps[5]
    snapshot = plan.steps[-3].expect.fields
    if (plan.times != 1 or first.command != plan.intercept or first.expect.fields["success"]
            or not first.expect.fields["error"].fields["streamSocket"]
            or snapshot["applicationFaults"] != [model.interrupt(dict(plan.action))]):
        raise ValueError("missing named application error")
    find = first.command == "find"
    argument = "filter" if find else "documents"
    failed = {"name": "find" if find else "insertMany", "object": "collection",
              "arguments": {argument: first.request[argument]}, "expectError": {"isError": True}}
    expected = [fault(plan), create, failed]
    checks = ["createEntities", "applicationError", "faultPlacement"]
    if suite == model.POOL:
        # No public libmongoc feed witnesses the CMAP waits or event order.
        events = [CLEAR, {"connectionCheckedInEvent": {}}]
        expected += [count_event(event, 1, wait=True) for event in events]
        if test["expectEvents"] != [{"client": "client", "eventType": "cmap", "events": events}]:
            raise ValueError("unreviewed CMAP order")
    else:
        last = plan.steps[-4]
        before, after = snapshot["operations"]
        if (not last.expect.fields["success"] or not after["socket"].fresh
                or before["command"] != plan.intercept or after["command"] != last.command):
            raise ValueError("missing connection replacement")
        if plan.socket_ms:
            expected.append({"name": "insertOne", "object": "collection",
                             "arguments": {"document": last.request["document"]}})
            checks.append("insertOne")
        else:
            wait = plan.steps[7]
            if (wait.request["waitFor"] != "unknown" or wait.request["count"] != 1
                    or wait.expect.fields["descriptions"].some != {"type": "Unknown"}):
                raise ValueError("missing wait for Unknown")
            expected += [count_event(UNKNOWN, 1, wait=True), count_event(CLEAR, 1, wait=True), write(last)]
            checks += ["waitForEvent", "insertMany"]
        count = snapshot["unknownCount"]
        expected += [count_event(UNKNOWN, count), count_event(CLEAR, count)]
        check_outcome(test, suite, plan)
        checks += ["unknownCount", "commandEvents", "readback"]
    if test["operations"] != expected:
        raise ValueError("unexpected application error operations")
    checks += ["unobservedPoolAt" + str(i) for i, op in enumerate(expected)
               if op["arguments"].get("event") in (CLEAR, {"connectionCheckedInEvent": {}})]
    return checks


def checkout(data, suite, plan):
    test, create = setup(data, suite, 0, plan)
    ready, attempt, observed = plan.steps[4:7]
    description = ready.expect.fields["descriptions"].some
    event = {"serverDescriptionChangedEvent": {"newDescription": description}}
    reply = attempt.expect.fields["reply"].fields
    labels = list(reply["errorLabels"].required)
    if (not plan.checkout or plan.retry_writes or plan.times != 1
            or ready.request["waitFor"] != "topology" or ready.request["count"] != 2
            or not observed.expect.fields["rttPoll"] or observed.expect.fields["accepted"] != 3
            or attempt.expect.fields["success"] or attempt.expect.fields["events"]
            or observed.expect.fields["writeConnections"] or observed.expect.fields["unknownCount"]
            or observed.expect.fields["greetingFaults"] != [model.interrupt(dict(plan.action))]
            or plan.steps[0].request["documents"] != plan.steps[-1].expect.fields["rows"]):
        raise ValueError("invalid interrupted application handshake")
    insert = {"name": "insertMany", "object": "collection",
              "arguments": {"documents": attempt.request["documents"]},
              "expectError": {"isError": True, "errorLabelsContain": labels}}
    if (test["operations"] != [create, count_event(event, 1, wait=True), fault(plan), insert]
            or test["expectEvents"] != [{"client": "client", "eventType": "cmap", "events": []}]):
        raise ValueError("unreviewed handshake failure")
    return ["createEntities", "waitForEvent", "faultPlacement", "handshakeLabels"]


def shutdown(data, suite, plan):
    test, create = setup(data, suite, 0, plan)
    seed, pair, _, wait, recovery, status, _, last = plan.steps[5:]
    observed = status.expect.fields
    if (not plan.after_insert or plan.times != 2 or pair.command != plan.intercept or not observed["overlap"]
            or not seed.expect.fields["success"] or not recovery.expect.fields["success"]
            or observed["applicationFaults"] != [model.interrupt(dict(plan.action))] * 2
            or wait.request["waitFor"] != "unknown" or wait.request["count"] != 1
            or wait.expect.fields["descriptions"].some != {"type": "Unknown"}
            or not all(o["socket"].fresh for o in observed["operations"][2:])):
        raise ValueError("unverified overlapping shutdown schedule")
    def control(name, **args):
        return {"name": name, "object": "testRunner", "arguments": args}

    def insert(step):
        return {"name": "insertOne", "object": "collection", "arguments": {"document": step.request["document"]}}

    threads = ["thread0", "thread1"]
    expected = [create, insert(seed), fault(plan),
                control("createEntities", entities=[{"thread": {"id": name}} for name in threads])]
    requests = [pair.request, pair.request["pairedCall"]]
    results = [pair.expect.fields, pair.expect.fields["pairedResult"].fields]
    for name, request, fields in zip(threads, requests, results, strict=True):
        event, = fields["events"]
        if (fields["success"] or fields["error"].fields["code"] != 91 or event["name"] != pair.command
                or request["api"] != pair.request["api"] or request["collection"] != last.request["collection"]):
            raise ValueError("unverified shutdown worker")
        find = pair.command == "find"
        arg = "filter" if find else "document"
        operation = {"name": "find" if find else "insertOne", "object": "collection",
                     "arguments": {arg: request[arg]}, "expectError": {"isError": True}}
        expected.append(control("runOnThread", thread=name, operation=operation))
    expected.extend(control("waitForThread", thread=name) for name in threads)
    expected += [count_event(UNKNOWN, 1, wait=True), count_event(CLEAR, 1, wait=True), insert(recovery),
                 count_event(UNKNOWN, observed["unknownCount"]), count_event(CLEAR, 1)]
    outcome = {"collectionName": suite, "databaseName": last.request["database"], "documents": last.expect.fields["rows"]}
    if test["operations"] != expected or test["outcome"] != [outcome]:
        raise ValueError("unreviewed shutdown operations")
    return ["createEntities", "insertOne", "faultPlacement", "runOnThread", "waitForThread",
            "shutdownError", "waitForEvent", "unknownCount", "readback", *pool_sites(expected)]


def cancel(data, plan):
    test, create = setup(data, model.CANCEL_SUITE, 0, plan)
    seed, retry, _, wait, after, status, _, last = plan.steps[5:]
    fields = status.expect.fields
    if (not plan.after_insert or not plan.cancel_check or not plan.retry_writes
            or plan.profile != "replica" or not fields["cancelledBeforeRetry"]
            or fields["operations"][2]["socket"].kind != DifferentFrom(Ref("failed", Kind.POSITIVE))
            or fields["applicationFaults"] != [{"closed": True}]
            or wait.request["waitFor"] != "unknown" or wait.request["count"] != 1
            or wait.expect.fields["descriptions"].some != {"type": "Unknown"}):
        raise ValueError("invalid monitor cancellation schedule")

    def insert(call, *, result=True):
        outcome = call.expect.fields
        op = {"name": "insertOne", "object": "collection", "arguments": {"document": call.request["document"]}}
        if not outcome["success"] or len(outcome["events"]) != (2 if call is retry else 1):
            raise ValueError("unverified retry attempts")
        if result:
            op["expectResult"] = {"insertedId": outcome["reply"].fields["insertedId"]}
        return op

    first, second = (event["command"].fields for event in retry.expect.fields["events"])
    if (first["lsid"]["id"].name != second["lsid"]["id"].name
            or first["txnNumber"].name != second["txnNumber"].name):
        raise ValueError("missing retry identity")
    expected = [create, insert(seed, result=False), fault(plan), insert(retry), count_event(UNKNOWN, 1, wait=True),
                count_event(CLEAR, 1, wait=True), insert(after), count_event(UNKNOWN, fields["unknownCount"]),
                count_event(CLEAR, 1)]
    outcome = {"collectionName": model.CANCEL_SUITE, "databaseName": last.request["database"],
               "documents": last.expect.fields["rows"]}
    if test["operations"] != expected or test["outcome"] != [outcome]:
        raise ValueError("unreviewed monitor cancellation operations")
    return ["createEntities", "insertOne", "faultPlacement", "insertedId", "waitForEvent", "unknownCount",
            "readback", "cancelledBeforeRetry", *pool_sites(expected)]


def queue(data, plan):
    test, create = setup(data, model.QUEUE_SUITE, 0, plan)
    seed, holder, wait, final, snapshot, _, last = plan.steps[5:]
    status = snapshot.expect.fields
    calls = [holder.request, *holder.request["queuedCalls"]]
    results = [holder.expect, *holder.expect.fields["queuedResults"]]
    if (not plan.queued or not plan.retry_writes or not plan.after_insert or plan.profile != "replica"
            or plan.times != 1 or status["applicationFaults"] != [model.interrupt(dict(plan.action))]
            or len(calls) != 6 or holder.expect.fields["checkoutStarts"] != 5
            or status["operations"][2]["socket"].kind != DifferentFrom(Ref("original", Kind.POSITIVE))
            or len(status["operations"]) != 9
            or wait.request["waitFor"] != "unknown" or wait.request["count"] != 1
            or wait.expect.fields["descriptions"].some != {"type": "Unknown"}):
        raise ValueError("invalid queue recovery")

    def runner(op, **args):
        return {"name": op, "object": "testRunner", "arguments": args}

    def insert(request, result):
        fields = result.fields
        if (not fields["success"] or len(fields["events"]) != (2 if request is holder.request else 1)
                or fields["reply"].fields["insertedId"] != request["document"]["_id"]
                or request["collection"] != last.request["collection"]):
            raise ValueError("unverified queued write")
        return {"name": "insertOne", "object": "collection", "arguments": {"document": request["document"]}}

    workers = ["thread" + str(i) for i in range(6)]
    expected = [create, insert(seed.request, seed.expect), fault(plan),
                runner("createEntities", entities=[{"thread": {"id": name}} for name in workers])]
    expected.extend(runner("runOnThread", thread=name, operation=insert(request, result))
                    for name, request, result in zip(workers, calls, results, strict=True))
    expected.extend(runner("waitForThread", thread=name) for name in workers)
    expected += [count_event(UNKNOWN, 1, wait=True), count_event(CLEAR, 1, wait=True),
                 insert(final.request, final.expect), count_event(UNKNOWN, status["unknownCount"]), count_event(CLEAR, 1)]
    outcome = {"collectionName": model.QUEUE_SUITE, "databaseName": last.request["database"],
               "documents": last.expect.fields["rows"]}
    if test["operations"] != expected or test["outcome"] != [outcome]:
        raise ValueError("unreviewed queued inserts")
    return ["createEntities", "insertOne", "faultPlacement", "runOnThread", "waitForThread", "checkoutStarts",
            "waitForEvent", "unknownCount", "readback", *pool_sites(expected)]


def handshakes(root):
    def source(suite):
        name = model.ROOT + suite
        return json.loads((root / "src/libmongoc/tests/json" / (name + ".json")).read_text())

    def record(suite, index, plan, checked):
        return {"suite": model.ROOT + suite, "testIndex": index, "status": "checked",
                "history": plan.name, "assertions": checked}

    for cases, build, verify in ((model.CASES, model.history, audit), (model.LATER, model.later, established)):
        for suite, index in cases:
            plan = build(suite, index)
            yield record(suite, index, plan, verify(source(suite), suite, index, plan))
    for cases, build, verify in ((model.APPLICATION, model.application, application),
                                 (model.CHECKOUT, model.checkout, checkout),
                                 (model.PAIRS, model.shutdown, shutdown)):
        for suite in cases:
            plan = build(suite)
            yield record(suite, 0, plan, verify(source(suite), suite, plan))
    for suite, build, verify in ((model.CANCEL_SUITE, model.cancel, cancel), (model.QUEUE_SUITE, model.queue, queue)):
        plan = build()
        yield record(suite, 0, plan, verify(source(suite), plan))
