"""Read budgets with explicit workload controls and a separate snapshot question."""

from dataclasses import replace

from . import replica
from .client import ClientHistory
from .cluster_parameters import Catalog, LIMIT, WIRE
from .model import Model
from .secure import Access, SHA256
from .snapshot import Snapshots, majority
from .terms import Contains, FreshPassword, Kind, Long, Number, OneOf, PendingSnapshot, Ref, SourceReview, Step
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
    unavailable = fail()
    # A future timestamp has never been issued by this deployment. Its
    # validity is distinct from the lagging-member case in the manual.
    no_data = replace(unavailable, absent=("cursor", "values"))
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
        # The no-auth deployment has no named principal. Keep the
        # prediction separate from the authenticated reader obligation.
        m.steps.append(Step((*WIRE, "read_limit.identity"), timed, OneOf((fail(50), answer)),
                            review=SourceReview("read_limit.default", fail(50))))
    else:
        m.steps.append(Step((*WIRE, "read_limit." + mode), timed, fail(50)))
    require(effective(reference, configured) is None, "unlimited control")
    m.steps.append(Step((*WIRE, "read_limit.work", "read_limit.zero"), {**base, "maxTimeMS": 0}, answer))
    m.steps.append(catalog.set({LIMIT: 0}))
    m.issue({"find": c, "filter": {"_id": 0}})
    return m.finish()


def histories():
    yield from probes()
    for name in ("find", "aggregate", "distinct", "count"):
        yield workload(name)
    yield workload("find", 0, 1)
    yield workload("find", 60000, 1)


def authenticated(name):
    app = Access(replica=True)
    app.bootstrap()
    users = [("operator", {"role": "root", "db": "admin"}), ("reader", {"role": "read", "db": "deadline"})]
    for user, role in users:
        app.send("client.limit_user", "admin", {"createUser": user, "pwd": FreshPassword(),
                 "mechanisms": [SHA256], "roles": [role]}, ok())
    for slot, (user, role) in enumerate(users):
        app.login("admin", user, slot)
        info = {"authenticatedUsers": [{"user": user, "db": "admin"}], "authenticatedUserRoles": [role]}
        app.send("client.secure_identity", "admin", {"connectionStatus": 1}, ok(authInfo=Contains(info)))

    def send(rule, slot, request, expected, *, success=True):
        cmd = dict(request)
        db = cmd.pop("$db")
        app.slot = slot
        app.send("client.limit_" + rule, db, cmd, expected, allowed=success)

    setup = workload(name).steps
    for step in setup[:7]:
        send("setup", 0, step.request, step.expect)
    base, answer = setup[7].request, setup[2].expect
    for slot, option in ((1, None), (0, None), (1, 0), (0, 1)):
        command = base if option is None else {**base, "maxTimeMS": option}
        ms = effective(command, 1, bypass=slot == 0)
        rule = ("bypass" if slot == 0 else "reader") if option is None else "explicit"
        send(rule, slot, command, fail(50) if ms else answer, success=ms is None)
    reset = setup[9]
    send("setup", 0, reset.request, reset.expect)
    send("reset", 1, base, answer)
    return ClientHistory("driver-read-limit-" + name, tuple(app.calls), replica.SECURE)


def clients():
    for name in ("find", "aggregate", "distinct", "count"):
        yield authenticated(name)
