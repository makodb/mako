"""Backup write barriers, two spellings of the timeout and prepared writes."""

from dataclasses import replace

from . import locks, owner_indexes, owners, partitions, prepared, replica, routing, secure
from .client import ClientHistory, ComparedCall
from .model import Model
from .option_pairs import monitored, rejection
from .terms import Contains, Long, Number, ShardResult, ShardResults, SourceReview, fail, ok, require

SUITE = "backup-barriers"
FIELD = "fsyncLockAcquisitionTimeoutMillis"
SYNTAX = "fsyncLockAcquisitionTimeout"
PREFIX = "prepared_fsync_"
PROBES = (FIELD, SYNTAX)
WAIT = {FIELD: "backup.wait", SYNTAX: "backup.syntax_wait"}
DEFAULT = 90000
BASELINE = "backup.default_wait"
DEADLINES = frozenset((*WAIT.values(), BASELINE))
TYPED = ("lock", FIELD, "$all", "$ownOps")


def name(option, wide):
    require(option in PROBES and type(wide) is bool, "manual spelling and integer width")
    return ("field" if option == FIELD else "syntax") + ("_long" if wide else "_int")


def acquire(option, wide):
    name(option, wide)
    value = Long(5000) if wide else 5000
    rule = "backup.timed" if option == FIELD else "backup.syntax"
    return locks.admin(rule, {"fsync": 1, "lock": True, option: value}, ok(lockCount=Number(1, True)))


def timed(option, wide):
    b = locks.Barrier(name(option, wide))
    b.insert(1)
    b.status()
    b.model.steps.append(acquire(option, wide))
    b.depth = 1
    b.status()
    b.insert(2)
    b.release()
    b.status()
    b.read()
    b.insert(3)
    b.read()
    return b.finish()


def invalid(option):
    # A mistyped acquire is the last request to its private process. Its
    # result cannot change the precondition of any other test.
    good = acquire(option, False)
    bad = {**good.request, option: "not a duration"}
    rule = "backup.field_type" if option == FIELD else "backup.syntax_type"
    other = "backup.field_lock" if option == FIELD else "backup.syntax_lock"
    # Only the longer spelling has a typed row in the manual field table.
    return replace(good, request=bad, rules=(*routing.WIRE, rule), expect=fail(),
                   review=SourceReview(other, good.expect),
                   invalid_type=option if option == FIELD else None)


def invalid_case(option):
    b = locks.Barrier("type_" + name(option, False))
    b.status()
    b.model.steps.append(invalid(option))
    return b.finish()


def option_control(path):
    """A malformed acquisition is terminal, even on the private driver deployment."""
    require(path in TYPED, "one documented backup or current operation field")
    barrier = locks.Barrier("option_" + path.removeprefix("$"))
    steps = barrier.model.steps
    if path in ("lock", FIELD):
        barrier.status()
        barrier.acquire(timed=path == FIELD)
        control = steps[-1]
        barrier.status()
        barrier.release()
        barrier.status()
    else:
        # The all-operations control has no filter whose precedence could
        # affect the result. The own-operations control selects an idle ns.
        controls = {p.name: p for p in locks.histories()}
        control = (controls["locks_all"].steps[0] if path == "$all"
                   else controls["locks_filters"].steps[1])
        steps.append(control)
    denied = rejection(routing.WIRE, control.request, path, "backup.option_type")
    rule = "backup.binary_lock" if control.command == "fsync" else "backup.binary_inventory"
    steps.append(replace(denied, review=SourceReview(rule, control.expect)))
    return barrier.finish()


def compare_terminal(client, rule, expected):
    # Preserve the exact submitted command in both event predicates.
    trial = client.steps[-1]
    require(not trial.expect.fields["success"] and trial.command in ("fsync", "currentOp"),
            "terminal backup rejection")
    success = Contains({"events": trial.expect.fields["events"], "success": True, "reply": expected}, ("error",))
    compared = ComparedCall.alongside(trial, rule, success)
    return replace(client, steps=(*client.steps[:-1], compared))


def clients():
    for path in TYPED:
        plan = option_control(path)
        calls = monitored(plan, "client.backup_option")
        yield compare_terminal(calls, "client.backup_control", plan.steps[-1].review.expect)
    for option in PROBES:
        for wide in False, True:
            a = secure.Access()
            for s in (acquire(option, wide), locks.counts().steps[-1]):
                body = dict(s.request)
                a.send("client.backup_timeout", body.pop("$db"), body, s.expect)
            if not wide:
                s = invalid(option)
                body = dict(s.request)
                a.send("client.backup_type", body.pop("$db"), body, s.expect, allowed=False)
            plan = ClientHistory("driver-locks_" + name(option, wide), tuple(a.calls))
            if not wide:
                plan = compare_terminal(plan, "client.backup_acquire", invalid(option).review.expect)
            yield plan


def limited(option=FIELD):
    require(option in PROBES, "declared acquisition timeout field")
    return {"fsync": 1, "lock": True, option: 250}


def abort_local():
    # Majority acknowledgement may itself wait behind the backup lock.
    abort = prepared.abort()
    return replace(abort, request={**abort.request, "writeConcern": {"w": 1}})


def deadline(option=FIELD, *, baseline=False):
    """Terminal check. The adapter aborts the private fixture even after a missed deadline."""
    require(type(baseline) is bool, "known backup clock")
    if baseline:
        require(option in (None, FIELD, SYNTAX), "omitted or explicit default")
        stmt = {"fsync": 1, "lock": True}
        if option is not None:
            stmt[option] = DEFAULT
        suffix = {None: "omitted", FIELD: "field", SYNTAX: "syntax"}[option]
        db = PREFIX + "default_" + suffix
        rule = BASELINE
    else:
        stmt = limited(option)
        db = PREFIX + ("deadline" if option == FIELD else "syntax_deadline")
        rule = WAIT[option]
    return prepared.schedule(db, (*prepared.begin(db), prepared.setup(),
                                  locks.admin(rule, stmt, fail())))


def deadlines():
    for option in PROBES:
        yield deadline(option)
    for option in (None, *PROBES):
        yield deadline(option, baseline=True)


def worker():
    match = {"desc": "fsyncLockWorker", "waitingForLock": True}
    pipeline = [{"$currentOp": {"allUsers": True, "idleConnections": True}},
                {"$match": match}, {"$project": {"_id": 0, "desc": 1, "waitingForLock": 1}}]
    stmt = {"aggregate": 1, "pipeline": pipeline, "cursor": {}}

    def batch(rows):
        return ok(cursor=Contains({"firstBatch": rows, "id": Long(0)}))

    return replace(locks.admin("backup.worker", stmt, batch([match])), pending=batch([]))


def contended(commit, option=FIELD):
    """Hold the transaction until its independent backup worker is queued."""
    require(type(commit) is bool, "transaction decision")
    db = PREFIX + ("" if option == FIELD else "syntax_") + ("commit" if commit else "abort")
    steps = [*prepared.begin(db), prepared.setup(), worker(), prepared.setup(True)]
    if commit:
        cmd = {"commitTransaction": 1, **prepared.FIELDS, "commitTimestamp": prepared.TS,
               "writeConcern": {"w": 1}}
        steps.append(locks.admin("prepared.commit", cmd, ok()))
    else:
        steps.append(abort_local())
    acquire = locks.admin("backup.queued", {"fsync": 1, "lock": True}, ok(lockCount=Number(1, True)))
    release = locks.admin("backup.released", {"fsyncUnlock": 1}, ok(lockCount=Number(0, True)))
    steps.extend((replace(acquire, start_before=3), release, prepared.read(db, commit)))
    steps.append(locks.admin("backup.retry", limited(option), ok(lockCount=Number(1, True))))
    steps.extend((release, prepared.read(db, commit), prepared.end()))
    return prepared.schedule(db, tuple(steps))


def conflicts():
    yield from deadlines()
    for option in PROBES:
        yield contended(False, option)
        yield contended(True, option)


def member_status(b):
    b.status()
    status = b.model.steps.pop()
    # Unrelated internal operations can include repeated field names.
    # Filter to an idle namespace and still require top-level lock state.
    idle = {**status.request, "ns": "absent.unused"}
    info = replace(status.expect, fields={**status.expect.fields, "inprog": []})
    status = replace(status, request=idle, expect=info)
    rules = (*routing.WIRE, "backup.member")
    b.model.steps.extend((replace(status, on_member=True, rules=rules),
                          owners.DataStep(rules, status.request, status.expect)))


def distributed(*, counts):
    """Quiesce both owners, then address one distinct point in each range."""
    require(type(counts) is bool, "cluster backup probe")
    label = "cluster_backup_" + ("counts" if counts else "writes")
    b = locks.Barrier(label)
    b.model = Model(label, "reports", "route_" + label)
    m = b.model
    intervals = partitions.prepare(m, equality=True)
    require(intervals.owner(-5) != intervals.owner(7), "distinct shard targets")
    if counts:
        for n in (1, 2, 1, 0):
            cmd = {"fsync": 1, "lock": True} if n > b.depth else {"fsyncUnlock": 1}
            results = tuple(ShardResult(member, ok(lockCount=Number(n, True)))
                            for member in owner_indexes.MEMBERS.values())
            # SERVER-90566 shows the additional "all" wrapper on both
            # acquisitions. The release uses a direct per-shard map.
            slots = {"raw": ShardResults(results)}
            expect = ok(all=Contains(slots)) if "fsync" in cmd else ok(**slots)
            m.steps.append(locks.admin("backup.shard_counts", cmd, expect))
            b.depth = n
            member_status(b)
    else:
        m.steps.append(locks.admin("backup.no_lock", {"fsyncUnlock": 1}, fail()))
        member_status(b)
        m.steps.append(locks.admin("backup.cluster", {"fsync": 1, "lock": True}, ok()))
        b.depth = 1
        member_status(b)
        b.read()
        b.insert(-5)
        b.insert(7)
        m.steps.append(locks.admin("backup.cluster", {"fsyncUnlock": 1}, ok()))
        b.depth = 0
        member_status(b)
        b.read()
        b.insert(-5)
        b.insert(7)
        m.steps.append(locks.admin("backup.cluster", {"fsync": 1, "lock": False}, ok()))
        b.insert(9)
    b.read()
    partitions.resident(m, intervals)
    return replace(b.finish(), profile=replica.SHARDS)


def paired():
    yield distributed(counts=False)
    yield distributed(counts=True)


def histories():
    for path in TYPED:
        yield option_control(path)
    for option in PROBES:
        yield timed(option, False)
        yield timed(option, True)
        yield invalid_case(option)
    yield from conflicts()
    yield from paired()
