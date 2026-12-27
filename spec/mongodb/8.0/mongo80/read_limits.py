"""Read budgets, caller privileges and snapshot admission on a private primary."""

from dataclasses import replace

from . import replica
from .client import ClientHistory
from .cluster_parameters import Catalog, LIMIT, WIRE
from .model import Model
from .secure import Access, SHA256
from .snapshot import Snapshots, majority
from .terms import Bind, Contains, FreshPassword, Kind, Long, Number, PendingSnapshot, Ref, SourceReview, Step
from .terms import fail, ok, require


READS = {"aggregate", "count", "dbHash", "distinct", "find"}


def effective(command, configured, *, bypass=False):
    """Milliseconds available for server processing. None denotes no time limit."""
    name = next(iter(command))
    require(type(configured) in (int, Long) and configured >= 0 and type(bypass) is bool,
            "nonnegative cluster limit and explicit privilege")
    if "maxTimeMS" in command:
        ms = command["maxTimeMS"]
        require(type(ms) in (int, Long) and ms >= 0, "nonnegative operation deadline")
        return ms or None
    if bypass or name not in READS:
        return None
    if name == "aggregate" and any("$merge" in stage or "$out" in stage for stage in command["pipeline"]):
        return None
    return configured or None


def schedule(name, configured, explicit=None):
    require(name in ("find", "aggregate", "distinct"), "snapshot-capable command")
    mode = "default" if explicit is None else "override" if configured else "explicit"
    s = Snapshots("read_limit_" + mode + "_" + name)
    m, c, catalog = s.model, s.collection, Catalog()
    reader = s.start()
    majority(m, {"insert": c, "documents": [{"_id": 1, "v": 42}]})
    m.steps.append(catalog.set({LIMIT: configured}))
    m.steps.append(catalog.get(LIMIT))
    anchor = s.read(name, reader)
    # The command remains the same apart from the time selection and
    # explicit deadline. Never change the deployment's logical clock.
    request = dict(m.steps[-1].request)
    wait = PendingSnapshot(Ref(anchor.name, Kind.LOGICAL_TIME))
    request["readConcern"] = {"level": "snapshot", "atClusterTime": wait}
    if explicit is not None:
        request["maxTimeMS"] = explicit
    require(effective(request, catalog.values[LIMIT]) == 80, "bounded 80 ms snapshot wait")
    unavailable = fail(72)
    # A future timestamp has never been issued by this deployment. Its
    # validity is distinct from the lagging-member case in the manual.
    no_data = Contains({**unavailable.fields, "codeName": "InvalidOptions"}, ("cursor", "values"))
    m.steps.append(Step((*WIRE, "read_limit.unreached"), request, no_data,
                        review=SourceReview("read_limit.wait", fail(50))))
    m.steps.append(catalog.set({LIMIT: 0}))
    s.read(name, reader, anchor)
    s.manage("endSessions", reader)
    return s.finish()


def probes():
    for name in ("find", "aggregate", "distinct"):
        yield schedule(name, 0, 80)
        yield schedule(name, 80)
    yield schedule("find", 60000, 80)


def workload(name, configured=1, explicit=None):
    require(name in ("find", "aggregate", "distinct", "count"), "ordinary timed read")
    mode = "default" if explicit is None else "override" if configured else "explicit"
    m = Model("timer_" + mode + "_" + name, "samples", "deadline", profile="replica")
    catalog = Catalog()
    db, c = m.database, m.collection
    rows = [{"_id": i, "upper": 1024 + i % 3, "edge": 2 * i} for i in range(256)]
    majority(m, {"insert": c, "documents": rows})
    # Only row zero has 1023 integers strictly between edge and upper.
    matching = [row for row in rows if row["upper"] - 1 - row["edge"] == 1023]
    elements = {"$filter": {"input": {"$range": [0, "$upper"]}, "cond": {"$gt": ["$$this", "$edge"]}}}
    predicate = {"$expr": {"$eq": [{"$size": elements}, 1023]}}
    cursor = ok(cursor=Contains({"id": Long(0), "ns": db + "." + c, "firstBatch": matching}))
    command, answer = {
        "find": ({"find": c, "filter": predicate}, cursor),
        "aggregate": ({"aggregate": c, "pipeline": [{"$match": predicate}], "cursor": {}}, cursor),
        "distinct": ({"distinct": c, "key": "_id", "query": predicate},
                     ok(values=[row["_id"] for row in matching])),
        "count": ({"count": c, "query": predicate}, ok(n=Number(len(matching), True)))
    }[name]
    base = {**command, "$db": db}
    reference = {**base, "comment": m.name, "maxTimeMS": 0}
    m.steps.append(Step((*WIRE, "profile.activate"), {"profile": 2, "$db": db}, ok()))
    m.steps.append(Step((*WIRE, "read_limit.work"), reference, answer))
    m.steps.append(Step((*WIRE, "profile.activate"), {"profile": 0, "$db": db}, ok()))
    observed = {"find": "system.profile", "filter": {"command.comment": m.name, "millis": {"$gte": 5}},
                "projection": {"_id": 0, "command.comment": 1}, "$db": db}
    evidence = [{"command": {"comment": m.name}}]
    m.steps.append(Step((*WIRE, "read_limit.control"), observed,
                        ok(cursor=Contains({"id": Long(0), "firstBatch": evidence}))))
    m.steps.extend([catalog.set({LIMIT: configured}), catalog.get(LIMIT)])
    timed = base if explicit is None else {**base, "maxTimeMS": explicit}
    require(effective(timed, configured) == 1, "one millisecond after a five millisecond control")
    if explicit is None:
        # This control runs without access control. The restricted reader
        # and the named bypass principal run in separate secure histories.
        m.steps.append(Step((*WIRE, "read_limit.identity"), timed, answer,
                            review=SourceReview("read_limit.default", fail(50))))
    else:
        m.steps.append(Step((*WIRE, "read_limit." + mode), timed, fail(50)))
    require(effective(reference, configured) is None, "unlimited control")
    m.steps.append(Step((*WIRE, "read_limit.work", "read_limit.zero"), {**base, "maxTimeMS": 0}, answer))
    m.steps.append(catalog.set({LIMIT: 0}))
    m.issue({"find": c, "filter": {"_id": 0}})
    return m.finish()


def histories():
    from .diagnostics import diagnostic

    yield from probes()
    for name in ("find", "aggregate", "distinct", "count"):
        h = workload(name)
        yield replace(h, steps=(diagnostic({"connectionStatus": 1}), *h.steps))
    yield workload("find", 0, 1)
    yield workload("find", 60000, 1)


def principals(role):
    app = Access(replica=True)
    app.bootstrap()
    require(role in ("read", "readWrite", "measure"), "known application grant")
    if role == "measure":
        grants = [{"resource": {"db": "deadline", "collection": ""}, "actions": ["dbHash"]}]
        app.send("client.limit_grant", "admin", {"createRole": role, "roles": [], "privileges": grants}, ok())
    db = "admin" if role == "measure" else "deadline"
    users = [("operator", {"role": "root", "db": "admin"}), ("reader", {"role": role, "db": db})]
    for user, grant in users:
        app.send("client.limit_user", "admin", {"createUser": user, "pwd": FreshPassword(),
                 "mechanisms": [SHA256], "roles": [grant]}, ok())
    for slot, (user, grant) in enumerate(users):
        app.login("admin", user, slot)
        info = {"authenticatedUsers": [{"user": user, "db": "admin"}], "authenticatedUserRoles": [grant]}
        app.send("client.secure_identity", "admin", {"connectionStatus": 1}, ok(authInfo=Contains(info)))

    def send(rule, slot, request, expected, *, success=True):
        cmd = dict(request)
        db = cmd.pop("$db")
        app.slot = slot
        app.send("client.limit_" + rule, db, cmd, expected, allowed=success)

    # The caller keeps the public command API, APM observations and
    # application result bound to the same private connection.
    return app, send


def authenticated(name, *, writing=False):
    require(not writing or name == "aggregate", "write pipeline")
    app, send = principals("readWrite" if writing else "read")
    setup = workload(name).steps
    for step in setup[:7]:
        send("setup", 0, step.request, step.expect)
    base, answer = setup[7].request, setup[2].expect
    send("longer", 1, {**base, "maxTimeMS": 50000}, answer)
    if writing:
        send("output_control", 1, base, fail(50), success=False)
        for stage in ("$out", "$merge"):
            destination = stage[1:] + "_target"
            seed = {"_id": 91, "prior": True}
            send("output_seed", 1, {"insert": destination, "documents": [seed], "$db": "deadline"}, ok(n=Number(1)))
            pipeline = [*base["pipeline"], {stage: destination}]
            command = {**base, "pipeline": pipeline}
            require(effective(command, 1) is None, "terminal stage writes")
            stored = answer.fields["cursor"].fields["firstBatch"] + ([seed] if stage == "$merge" else [])
            result = ok(cursor=Contains({"id": Long(0), "ns": "deadline." + destination, "firstBatch": stored}))
            after = {"find": destination, "sort": {"_id": 1}, "maxTimeMS": 0, "$db": "deadline"}
            send("output", 1, command, ok(cursor=Contains({"firstBatch": [], "id": Long(0)})))
            send("output_rows", 1, after, result)
            # Repeating the same writes is idempotent. Do not assume a
            # particular number of partial writes by an interrupted merge.
            send("output_explicit", 1, {**command, "maxTimeMS": 1}, fail(50), success=False)
            send("output_rows", 1, after, result)
        reset = setup[9]
        send("setup", 0, reset.request, reset.expect)
        send("reset", 1, base, answer)
        return ClientHistory("driver-read-limit-output", tuple(app.calls), replica.SECURE)
    for slot, option in ((1, None), (0, None), (1, 0), (0, 1)):
        command = base if option is None else {**base, "maxTimeMS": option}
        ms = effective(command, 1, bypass=slot == 0)
        rule = ("bypass" if slot == 0 else "reader") if option is None else "explicit"
        send(rule, slot, command, fail(50) if ms else answer, success=ms is None)
    reset = setup[9]
    send("setup", 0, reset.request, reset.expect)
    send("reset", 1, base, answer)
    return ClientHistory("driver-read-limit-" + name, tuple(app.calls), replica.SECURE)


def timed_hash():
    """Make a measured on-server workload without a large serialized fixture."""
    from .terms import ServerDuration

    app, send = principals("measure")
    db, source, target = "deadline", "origin", "measured"
    count = 16384
    send("hash_setup", 0, {"insert": source, "documents": [{"_id": 1}], "$db": db}, ok(n=Number(1)))
    pipeline = [{"$project": {"ids": {"$range": [0, count]}, "_id": 0}},
                {"$unwind": "$ids"}, {"$project": {"_id": "$ids", "v": {"$literal": "x" * 1024}}},
                {"$out": target}]
    send("hash_setup", 0, {"aggregate": source, "pipeline": pipeline, "cursor": {}, "$db": db},
         ok(cursor=Contains({"firstBatch": [], "id": Long(0)})))
    send("hash_setup", 0, {"count": target, "$db": db}, ok(n=Number(count, True)))
    request = {"dbHash": 1, "collections": [target], "$db": db}

    def answer(*, first=False):
        def captured(label, kind):
            return Bind(label, kind) if first else Ref(label)
        return ok(host=Kind.NONEMPTY, collections={target: captured("singleHash", Kind.CHECKSUM)},
                  uuids={target: captured("hashCollection", Kind.UUID)}, capped=[],
                  timeMillis=ServerDuration(5) if first else Kind.NONNEGATIVE_NUMBER,
                  md5=captured("dbChecksum", Kind.CHECKSUM))

    send("hash_control", 1, {**request, "maxTimeMS": 0}, answer(first=True))
    catalog = Catalog()
    for step in (catalog.set({LIMIT: 1}), catalog.get(LIMIT)):
        send("setup", 0, step.request, step.expect)
    send("hash_default", 1, request, fail(50), success=False)
    send("hash_longer", 1, {**request, "maxTimeMS": 50000}, answer())
    send("hash_bypass", 0, request, answer())
    send("hash_explicit", 0, {**request, "maxTimeMS": 1}, fail(50), success=False)
    reset = catalog.set({LIMIT: 0})
    send("setup", 0, reset.request, reset.expect)
    send("hash_reset", 1, request, answer())
    return ClientHistory("driver-read-limit-dbhash", tuple(app.calls), replica.SECURE)


def clients():
    for name in ("find", "aggregate", "distinct", "count"):
        yield authenticated(name)
    yield authenticated("aggregate", writing=True)
    yield timed_hash()
