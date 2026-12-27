"""Hold an awaitData request as an applied position becomes majority committed."""

from dataclasses import dataclass

from . import replica, voters
from .primary_catchup import Fixture, STOP
from .terms import Bag, Bind, Contains, EarlierTime, History, Kind, LaterTime, Number
from .terms import Ref, TimeFloor, Violation, fail, ok, require

SUITE = "await-commit"
NAME = "voter_await_commit"
ROLES = ("primary", "reader", "pauseA", "pauseB", "pauseC")
HOSTS = tuple(Ref("awaitHost" + str(i), Kind.STRING) for i in range(len(ROLES)))
PARK = "planExecutorHangBeforeShouldWaitForInserts"
DB, COLL = "await_commit", "capped"
NS = DB + "." + COLL
READ = {"mode": "secondaryPreferred"}
LIVE = Ref("awaitCursor", Kind.LIVE_CURSOR)
TERM = Ref("awaitTerm", Kind.POSITIVE_INT64)
SEED = Ref("awaitSeed", Kind.LOGICAL_TIME)
KNOWN = Ref("awaitKnown")
AFTER = Ref("awaitAdvanced")
MAX_MS = 180000
ROWS = [{"_id": i} for i in range(3)]


@dataclass(frozen=True)
class Gate:
    via: str
    point: str
    action: str

    def command(self, count=None):
        require((self.point == PARK and self.via == "reader") or (self.point == STOP and self.via in ROLES[2:]),
                "owned awaitData control")
        if self.action == "wait":
            require(Kind.NONNEGATIVE.accepts(count) and count < 2**31 - 1, "next fail point entry")
            request = {"waitForFailPoint": self.point, "timesEntered": int(count) + 1, "maxTimeMS": 30000}
            return Fixture(self.via, {**request, "$db": "admin"}, ok())
        require(self.action in ("enable", "disable") and count is None, "a single fail point change")
        on = self.action == "enable"
        body = {"configureFailPoint": self.point, "mode": "alwaysOn" if on else "off"}
        if on and self.point == PARK:
            body["data"] = {"namespace": NS}
        return Fixture(self.via, {**body, "$db": "admin"}, ok(count=Kind.NONNEGATIVE) if on else ok())


@dataclass(frozen=True)
class Controlled(voters.MemberStep):
    before: tuple[Gate, ...] = ()


def bindings(addresses):
    require(len(addresses) == len(set(addresses)) == len(HOSTS)
            and all(type(s) is str and s for s in addresses), "five distinct addresses")
    return {h.name: addr for h, addr in zip(HOSTS, addresses)}


def operation(rule, body, reply, *, via="primary", db=DB, **opts):
    return Controlled((*voters.WIRE, rule), {**body, "$db": db}, reply, via=via, **opts)


def setup():
    members = [{"_id": i, "host": address, "priority": int(i == 0)} for i, address in enumerate(HOSTS)]
    config = {"_id": replica.SET_NAME, "members": members, "settings": {"chainingAllowed": False}}
    yield operation("await.setup", {"replSetInitiate": config}, ok(), via="initiator", db="admin")
    for i, role in enumerate(ROLES):
        yield operation("await.roles", {"hello": 1},
                        ok(setName=replica.SET_NAME, primary=HOSTS[0], me=HOSTS[i], secondary=i != 0,
                           isWritablePrimary=i == 0, hosts=[HOSTS[0]], passives=Bag(list(HOSTS[1:]))),
                        via=role, db="admin")
    rows = Bag([Contains({**m, "priority": Number(m["priority"]), "votes": Number(1, True)}) for m in members])
    view = Contains({"_id": replica.SET_NAME, "members": rows, "settings": Contains({"chainingAllowed": False})})
    yield operation("await.setup", {"replSetGetConfig": 1}, ok(config=view), db="admin")
    yield operation("await.default", {"setDefaultRWConcern": 1, "defaultWriteConcern": {"w": 1},
                                      "writeConcern": {"w": "majority"}},
                    ok(defaultWriteConcern=Contains({"w": Number(1, True)})), db="admin")
    yield operation("await.cap", {"create": COLL, "capped": True, "size": 2048,
                                  "writeConcern": {"w": 5, "wtimeout": 20000}}, ok())


def batch(first, rows):
    handle = Bind(LIVE.name, LIVE.kind) if first else LIVE
    key = "firstBatch" if first else "nextBatch"
    return ok(cursor=Contains({"id": handle, "ns": NS, key: rows}))


def position(*, saved=False, armed=False, after=False):
    require(sum((saved, armed, after)) == 1, "one observation phase")
    term = Bind(TERM.name, TERM.kind) if saved else TERM
    before = (Gate("reader", PARK, "enable"),) if armed else ()

    def status(committed, applied):
        clocks = {"lastCommittedOpTime": Contains({"ts": committed, "t": TERM}),
                  "appliedOpTime": Contains({"ts": applied, "t": TERM})}
        return ok(myState=2, term=term, optimes=Contains(clocks))

    if after:
        result = status(TimeFloor(AFTER), TimeFloor(AFTER))
        pending = status(EarlierTime(AFTER), TimeFloor(KNOWN))
    else:
        applied = Bind(KNOWN.name, TimeFloor(SEED)) if saved else TimeFloor(KNOWN)
        result = status(EarlierTime(SEED), applied)
        pending = None
    return operation("await.advanced" if after else "await.behind", {"replSetGetStatus": 1}, result,
                     via="reader", db="admin", before=before, pending=pending)


def history():
    pause = tuple(Gate(role, STOP, action) for action in ("enable", "wait") for role in ROLES[2:])
    resume = (Gate("reader", PARK, "wait"), *(Gate(role, STOP, "disable") for role in ROLES[2:]))
    seed = operation("await.seed", {"insert": COLL, "documents": ROWS[:2],
                                    "writeConcern": {"w": 2, "wtimeout": 15000}},
                     ok(n=Number(2, True), operationTime=Bind(SEED.name, SEED.kind)), before=pause)
    initial = {"find": COLL, "batchSize": 2, "tailable": True, "awaitData": True,
               "$readPreference": READ, "readConcern": {"level": "local", "afterClusterTime": SEED},
               "maxTimeMS": 20000}
    opened = operation("await.open", initial, batch(True, ROWS[:2]), via="reader")
    new = operation("await.insert", {"insert": COLL, "documents": ROWS[2:],
                                     "writeConcern": {"w": 5, "wtimeout": 20000}},
                    ok(n=Number(1, True), operationTime=Bind(AFTER.name, LaterTime(KNOWN))), before=resume)
    base = {"getMore": LIVE, "collection": COLL, "batchSize": 2, "$readPreference": READ}
    waiting = {**base, "maxTimeMS": MAX_MS, "lastKnownCommittedOpTime": {"ts": KNOWN, "t": TERM}}
    more = operation("await.early", waiting, batch(False, []), via="reader", start_before=3,
                     before=(Gate("reader", PARK, "disable"),))
    steps = [*setup(), seed, opened, position(saved=True), position(armed=True), new, position(after=True), more]
    for rows in (ROWS[2:], []):
        steps.append(operation("await.follow", {**base, "maxTimeMS": 150}, batch(False, rows), via="reader"))
    kill = {"killCursors": COLL, "cursors": [LIVE]}
    steps.append(operation("cursor.kill", kill, ok(cursorsKilled=[LIVE]), via="reader"))
    steps.append(operation("cursor.closed", base, fail(43), via="reader"))
    return History(NAME, tuple(steps), replica.VOTERS)


def observation(started, releasing, finished):
    """Conservative upper bound, measured from before dispatch through validation."""
    if (not all(type(v) is int for v in (started, releasing, finished))
            or not 0 <= started <= releasing <= finished or finished - started >= MAX_MS * 1_000_000):
        raise Violation("awaitData completion before the command deadline is unproven")
    return {"history": NAME, "beforeReleaseNS": releasing - started, "elapsedNS": finished - started}
