"""Published load_balancers programs on a private pair of MongoDB 8.0 routers.

Each row fixes three ordered languages independently. Operations run on
named entities. Each event channel observes the same run. There is no
order between channels. An empty column means no assertion on that
channel. See published_balance for source and assertion site checks.
"""

from dataclasses import replace

from . import pool_events, replica, routing
from .terms import Contains, Elements, Kind, Number, TextIncludes, require


SUITE = "balanced-pools"
ROOT = "load_balancers/"
SDAM = "sdam-error-handling"
TXN = "transactions"
QUEUE = "wait-queue-timeouts"
MONITOR = "event-monitoring"
SELECT = "server-selection"
CURSOR = "cursors"
SECURE = (SDAM, 2)
PROFILE = replica.BALANCED
AUTH = replica.AUTH_BALANCED
CONFIGURE = "configureFailPoint"
OFF = {CONFIGURE: "failCommand", "mode": "off"}
APP = "lbSDAMErrorTestClient"
TRANSIENT = "TransientTransactionError"
PREF = {"mode": "secondaryPreferred"}
SCHEDULES = {
    "cursors": (
        ("allDocs idle", "allDocs full", "ready out in"),
        ("open pinned doc1 doc2 doc3 idle close", "batch first more end", "ready out in"),
        ("open pinned close idle", "batch first kill killed", "ready out in"),
        ("dropMore open pinned doc1 doc2 moreLost pinned close idle",
         "batch first more moreFailed", "ready out in out in error"),
        ("dropKill open pinned close idle", "batch first kill killFailed", "ready out in out in error"),
        ("rejectMore open doc1 doc2 moreError pinned close idle",
         "batch first more moreFailed kill killed", "ready out in out in"),
        ("aggregate idle", "aggregate aggregated more end", "ready out in"),
        ("collections idle", "collections listed getNames end", "ready out in"),
        ("indexX indexY indexes idle",
         "indexX indexed indexY indexed indexes metadata more end", "ready out in out in out in"),
        ("watch pinned stopWatch idle", "watch aggregated kill killed", "ready out in"),
    ),
    "event-monitoring": (
        ("write", "writeId wroteId", ""),
        ("syntax", "findId failedId", ""),
        ("dropFind lostFind", "findId failedId", "clearId"),
    ),
    "sdam-error-handling": (
        ("multiA multiB close closeB stopService interrupted nextWrite",
         "", "new ready out new ready out in in out in out clear in stale out in"),
        ("rejectHello helloError", "", "new error rejected"),
        ("dropAuth authError", "", "new clear error rejected"),
        ("dropBoth singleA singleB first first moreLost close second second secondLost closeB",
         "", "new ready out new ready out clear in closed in closed"),
    ),
    "server-selection": (
        ("preference", "preference", ""),
    ),
    "transactions": (
        ("write write reuse", "", ""),
        ("begin insert pinned insert insert insert insert insert pinned commit",
         "insert insert insert insert insert insert commit", "ready out"),
        ("begin insert pinned commit pinned commit commit commit pinned",
         "insert commit commit commit commit", "ready out"),
        ("failInsert begin insert51 pinned", "insert", "ready out in out"),
        ("failCommit begin insert commit51 pinned", "insert commit", "ready out in out"),
        ("failAbort begin insert abort idle", "insert abort", "ready out in out in"),
        ("lockInsert begin insert24 idle abort idle", "insert abort", "ready out in out in out in"),
        ("netInsert begin writeLost idle abort idle", "insert abort", "ready out in out in error ready out in"),
        ("lockCommit begin insert commit24 idle", "insert commit", "ready out in out in"),
        ("netCommit begin insert retryCommit idle",
         "insert commit commit", "ready out in out in error ready out in"),
        ("lockAbort begin insert abort idle", "insert abort", "ready out in out in"),
        ("netAbort begin insert abort idle", "insert abort abort", "ready out in out in error ready out in"),
        ("begin insert abort idle", "insert abort", "ready out in"),
        ("begin insert commit pinned begin idle insert pinned commit",
         "insert commit insert commit", "ready out in out"),
        ("begin insert commit pinned insert idle", "insert commit insert", "ready out in out in"),
        ("begin insert pinned txnCursor pinned close pinned abort idle",
         "insert find kill abort", "ready out in"),
    ),
    "wait-queue-timeouts": (
        ("open cursorWait", "", "out timeout"),
        ("begin insert txnWait", "", "out timeout"),
    ),
}
CHECKS = {
    CURSOR: ("cursor", "find"),
    MONITOR: ("monitor", "find"),
    SDAM: ("generation", "insert"),
    SELECT: ("preference", "find"),
    TXN: ("transaction", "insert"),
    QUEUE: ("saturation", "insert"),
}


def bootstrap():
    first, primary = routing.bootstrap().steps[:2]
    return replace(replica.secure_bootstrap(), name=replica.SETUPS[AUTH], profile=AUTH, steps=(
        replace(first, rules=(*first.rules, "wire.secure_init")),
        replace(primary, rules=(*primary.rules, "wire.secure_init", "wire.tls"))))


def client(name, multiple, observe=(), options=None):
    data = {"id": name, "useMultipleMongoses": multiple}
    if options:
        data["uriOptions"] = options
    if observe:
        data["observeEvents"] = list(observe)
    return {"client": data}


def database(name, identifier, owner):
    return {"database": {"id": identifier, "client": owner, "databaseName": name}}


def collection(name, identifier, db, *, preference=False):
    spec = {"id": identifier, "database": db, "collectionName": name}
    if preference:
        spec["collectionOptions"] = {"readPreference": PREF}
    return {"collection": spec}


def seed(db, name, full=True):
    docs = [{"_id": n} for n in range(1, 4)] if full else []
    return {"databaseName": db, "collectionName": name, "documents": docs}


def layout(key):
    start = "commandStartedEvent"
    commands = (start, "commandSucceededEvent", "commandFailedEvent")
    ready, closed, take, give = ("connection" + name + "Event" for name in ("Ready", "Closed", "CheckedOut", "CheckedIn"))
    failed, cleared = "connectionCheckOutFailedEvent", "poolClearedEvent"
    if key == SDAM:
        entities = [client("failPointClient", False)]
        initial = []
        for label in ("single", "multi"):
            db, coll, owner = label + "DB", label + "Coll", label + "Client"
            options = {"retryWrites": False}
            if label == "single":
                options["appname"] = APP
            names = ("connectionCreatedEvent", ready, take, failed, give, closed, cleared)
            entities.extend([client(owner, label == "multi", names, options),
                             database(db, db, owner), collection(coll, coll, db)])
            initial.append(seed(db, coll))
        return entities, initial
    names = {CURSOR: (*commands, ready, closed, take, give), MONITOR: (*commands, cleared),
             SELECT: (start,), TXN: (start, ready, closed, take, give), QUEUE: (take, failed)}
    options = {MONITOR: {"retryReads": False}, QUEUE: {"maxPoolSize": 1, "waitQueueTimeoutMS": 50}}
    entities = [client("client0", True, names[key], options.get(key))]
    if key in (TXN, QUEUE):
        entities.append({"session": {"id": "session0", "client": "client0"}})
    db = "database0" if key == MONITOR else "database0Name"
    entities.append(database(db, "database0", "client0"))
    initial = []
    for i in range(3 if key == CURSOR else 1):
        entities.append(collection(f"coll{i}", f"collection{i}", "database0", preference=key == SELECT))
        initial.append(seed(db, f"coll{i}", i == 0 and key not in (SELECT, MONITOR)))
    return entities, initial


def op(name, target="collection0", args=None, *, save=None, error=None, result=None, ignore=False):
    data = {"name": name, "object": target}
    if args is not None:
        data["arguments"] = args
    if save:
        data["saveResultAsEntity"] = save
    if error:
        data["expectError"] = error
    if result is not None:
        data["expectResult"] = result
    if ignore:
        data["ignoreResultAndError"] = True
    return data


def fault(command, code=None, *, owner="client0", times=1, app=False):
    data = {"failCommands": command.split()}
    if code is None:
        data["closeConnection"] = True
    else:
        data["errorCode"] = code
    if app:
        data["appName"] = APP
    control = {CONFIGURE: "failCommand", "mode": {"times": times}, "data": data}
    return op("failPoint", "testRunner", {"client": owner, "failPoint": control})


def operations():
    client_error = {"isClientError": True}
    nontransient = {"errorCode": 51, "errorLabelsOmit": [TRANSIENT]}
    transient = {"errorCode": 24, "errorLabelsContain": [TRANSIENT]}
    doc = {"document": {"x": 1}}
    insert = {**doc, "session": "session0"}
    batch = {"batchSize": 2}
    first = {"filter": {}, **batch}
    advance = "iterateUntilDocumentOrError"
    control = "failPointClient"
    out = {
        "allDocs": op("createFindCursor", args={"filter": {}}, save="cursor0"),
        "open": op("createFindCursor", args=first, save="cursor0"),
        "txnCursor": op("createFindCursor", args={**first, "session": "session0"}, save="cursor0"),
        "close": op("close", "cursor0"),
        "closeB": op("close", "cursor1"),
        "first": op(advance, "cursor0"),
        "second": op(advance, "cursor1"),
        "moreLost": op(advance, "cursor0", error=client_error),
        "secondLost": op(advance, "cursor1", error=client_error),
        "moreError": op(advance, "cursor0", error={"errorCode": 7}),
        "dropMore": fault("getMore"),
        "rejectMore": fault("getMore", 7),
        "dropKill": fault("killCursors"),
        "aggregate": op("aggregate", args={"pipeline": [], **batch}),
        "collections": op("listCollections", "database0", first),
        "indexes": op("listIndexes", args=batch),
        "watch": op("createChangeStream", args={"pipeline": []}, save="changeStream0"),
        "stopWatch": op("close", "changeStream0"),
        "write": op("insertOne", args=doc),
        "syntax": op("find", args={"filter": {"$or": True}}, error={"isError": True}),
        "dropFind": fault("find"),
        "lostFind": op("find", args={"filter": {}}, error=client_error),
        "stopService": fault("insert", 11600, owner="multiClient"),
        "interrupted": op("insertOne", "multiColl", doc, error={"errorCode": 11600}),
        "nextWrite": op("insertOne", "multiColl", doc),
        "rejectHello": fault("isMaster hello", 11600, owner=control, app=True),
        "helloError": op("insertOne", "singleColl", doc, error={"isError": True}),
        "dropAuth": fault("saslContinue", owner=control, app=True),
        "authError": op("insertOne", "singleColl", doc, error=client_error),
        "dropBoth": fault("getMore", owner=control, times=2),
        "preference": op("find", args={"filter": {}}),
        "reuse": op("assertSameLsidOnLastTwoCommands", "testRunner", {"client": "client0"}),
        "begin": op("startTransaction", "session0"),
        "insert": op("insertOne", args=insert),
        "commit": op("commitTransaction", "session0"),
        "abort": op("abortTransaction", "session0"),
        "insert51": op("insertOne", args=insert, error=nontransient),
        "insert24": op("insertOne", args=insert, error=transient),
        "commit51": op("commitTransaction", "session0", error=nontransient),
        "commit24": op("commitTransaction", "session0", error=transient),
        "writeLost": op("insertOne", args=insert, error={**client_error, "errorLabelsContain": [TRANSIENT]}),
        "retryCommit": op("commitTransaction", "session0", ignore=True),
    }
    for index, name in enumerate(("idle", "pinned")):
        out[name] = op("assertNumberConnectionsCheckedOut", "testRunner", {"client": "client0", "connections": index})
    for x in (1, 2, 3):
        out[f"doc{x}"] = op(advance, "cursor0", result={"_id": x})
    for key in "xy":
        out["index" + key.upper()] = op("createIndex", args={"keys": {key: 1}, "name": key + "_1"})
    for owner in ("single", "multi"):
        for i, label in enumerate("AB"):
            out[owner + label] = op("createFindCursor", owner + "Coll", first, save=f"cursor{i}")
    for label, name in (("Insert", "insert"), ("Commit", "commitTransaction"), ("Abort", "abortTransaction")):
        for action, code in (("fail", 51), ("lock", 24), ("net", None)):
            out[action + label] = fault(name, code)
    for n, label in enumerate(("cursorWait", "txnWait")):
        detail = (f"maxPoolSize: 1, connections in use by cursors: {1 - n}, connections in use by transactions: {n}, "
                  "connections in use by other operations: 0")
        out[label] = op("insertOne", args=doc, error={**client_error, "errorContains": detail})
    return out


def events():
    def event(name, phase="Started", **fields):
        return {"command" + phase + "Event": {"commandName": name, **fields}}

    def result(batch, cursor):
        value = {"cursor": {"id": cursor, batch: {"$$type": "array"}, "ns": string}}
        return event("find" if batch == "firstBatch" else "getMore", "Succeeded", reply=value)

    def started(name, **fields):
        return event(name, command={name: "coll0", **fields})

    string, long = {"$$type": "string"}, {"$$type": "long"}
    db, batch = "database0Name", {"batchSize": 2}
    out = {
        "allDocs": started("find", filter={}),
        "full": result("firstBatch", 0),
        "batch": started("find", filter={}, **batch),
        "first": result("firstBatch", long),
        "more": event("getMore", command={"getMore": long, "collection": "coll0"}),
        "getNames": event("getMore", command={"getMore": long, "collection": string}),
        "end": result("nextBatch", 0),
        "kill": event("killCursors"),
        "killed": event("killCursors", "Succeeded"),
        "killFailed": event("killCursors", "Failed"),
        "moreFailed": event("getMore", "Failed"),
        "aggregate": started("aggregate", cursor=batch),
        "aggregated": event("aggregate", "Succeeded"),
        "collections": event("listCollections", databaseName=db, command={"listCollections": 1, "cursor": batch}),
        "listed": event("listCollections", "Succeeded"),
        "indexed": event("createIndexes", "Succeeded"),
        "indexes": event("listIndexes", databaseName=db, command={"listIndexes": "coll0", "cursor": batch}),
        "metadata": event("listIndexes", "Succeeded"),
        "watch": event("aggregate"),
        "writeId": event("insert", hasServiceId=True),
        "wroteId": event("insert", "Succeeded", hasServiceId=True),
        "findId": event("find", hasServiceId=True),
        "failedId": event("find", "Failed", hasServiceId=True),
        "clearId": {"poolClearedEvent": {"hasServiceId": True}},
        "clear": {"poolClearedEvent": {}},
        "error": {"connectionClosedEvent": {"reason": "error"}},
        "stale": {"connectionClosedEvent": {"reason": "stale"}},
        "rejected": {"connectionCheckOutFailedEvent": {"reason": "connectionError"}},
        "preference": event("find", databaseName=db,
                            command={"find": "coll0", "filter": {}, "$readPreference": PREF}),
        "insert": event("insert"),
        "commit": event("commitTransaction"),
        "abort": event("abortTransaction"),
        "find": event("find"),
    }
    for key in "xy":
        out["index" + key.upper()] = started("createIndexes", indexes=[{"name": key + "_1", "key": {key: 1}}])
    for label, kind in (("ready", "Ready"), ("out", "CheckedOut"), ("in", "CheckedIn"),
                        ("new", "Created"), ("closed", "Closed"), ("timeout", "CheckOutFailed")):
        out[label] = {"connection" + kind + "Event": {}}
    return out


def template(key, index):
    require(key in SCHEDULES and type(index) is int and 0 <= index < len(SCHEDULES[key]), "load balancer test")
    names, commands, cmap = SCHEDULES[key][index]
    actions, observations = operations(), events()
    group = ("singleClient" if index else "multiClient") if key == SDAM else "client0"
    groups = []
    if commands:
        groups.append({"client": group, "events": [observations[label] for label in commands.split()]})
    if cmap:
        groups.append({"client": group, "eventType": "cmap", "events": [observations[label] for label in cmap.split()]})
    return [actions[label] for label in names.split()], groups


def predicate(value):
    if type(value) is dict:
        if "$$type" in value:
            require(len(value) == 1, "one BSON type assertion")
            return {"string": Kind.STRING, "long": Kind.INT64, "array": Elements(Contains({}))}[value["$$type"]]
        return {k: predicate(v) for k, v in value.items()}
    if type(value) is list:
        return [predicate(v) for v in value]
    return Number(value) if type(value) is int else value


def callback(event):
    (key, spec), = event.items()
    data = {k: Contains(predicate(v)) if k in ("command", "reply") else v for k, v in spec.items()}
    return {key: Contains(data)}


def expected(op):
    if op.get("ignoreResultAndError"):
        return Contains({})
    if "expectError" in op:
        criteria = op["expectError"]
        fields = {"success": False}
        if "errorContains" in criteria:
            fields["message"] = TextIncludes((criteria["errorContains"].casefold(),))
        if "errorCode" in criteria:
            fields["code"] = Number(criteria["errorCode"], True)
        if "isClientError" in criteria:
            fields["client"] = criteria["isClientError"]
        for assertion in ("errorLabelsContain", "errorLabelsOmit"):
            if assertion in criteria:
                require(criteria[assertion] == [TRANSIENT], "transaction label")
                fields["transient"] = assertion == "errorLabelsContain"
        return Contains(fields)
    expect = {"success": True}
    if "expectResult" in op:
        expect["document"] = Contains(predicate(op["expectResult"]))
    if op["name"] == "assertNumberConnectionsCheckedOut":
        expect["connections"] = op["arguments"]["connections"]
    if op["name"] == "assertSameLsidOnLastTwoCommands":
        expect["sameLsid"] = True
    return Contains(expect)


def program(key, index):
    actions, groups = template(key, index)
    entities, initial = layout(key)
    secure = (key, index) == SECURE
    req = {"entities": entities, "initial": initial, "operations": [], "channels": []}
    expect = {"results": [], "events": []}
    if secure:
        req["transition"] = {"transitionFromDedicatedConfigServer": 1}
        expect["authenticated"] = True
    for op in actions:
        request = {k: v for k, v in op.items() if k in ("name", "object", "saveResultAsEntity", "arguments")}
        if op["name"] == "assertNumberConnectionsCheckedOut":
            request["arguments"] = {"client": op["arguments"]["client"]}
        if op["name"] == "failPoint":
            req["disable"] = OFF
            expect["disabled"] = True
            expect["faults"] = op["arguments"]["failPoint"]["mode"]["times"]
        req["operations"].append(request)
        expect["results"].append(expected(op))
    for group in groups:
        req["channels"].append({"client": group["client"], "channel": group.get("eventType", "command")})
        expect["events"].append([callback(e) for e in group["events"]])
    rule, command = CHECKS[key]
    if key == CURSOR:
        command = {6: "aggregate", 7: "listCollections", 8: "listIndexes", 9: "aggregate"}.get(index, "find")
    if key == MONITOR and index == 0:
        command = "insert"
    if key == SDAM and index == 3:
        command = "find"
    rules = ("client.fault_lb_" + rule,)
    if "disable" in req:
        rules += ("client.fault_lb_control",)
    step = pool_events.Check(command, req, rules, expect)
    return pool_events.Program(f"balanced-{key}-{index}", (step,), AUTH if secure else PROFILE, ROOT + key, index)


def histories():
    return [program(key, index) for key, rows in SCHEDULES.items() for index in range(len(rows))]
