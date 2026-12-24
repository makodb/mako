"""Sequential logical sessions and cursor ownership on a fresh replica set."""

from dataclasses import replace
from hashlib import sha256

from . import replica
from .client import ComparedCall
from .histories import seed
from .model import Model
from .terms import Binary, Bind, Contains, Kind, Long, NamespaceIn, Number, Ref, SourceReview, Step, fail, ok, require


# Management commands can make this previously unknown session visible.
UNUSED = Binary(bytes.fromhex("8057d8206c814d17a94f68613febd530"), 4)
# This separate UUID occurs only as an equality filter in session listings.
LIST_ONLY = Binary(bytes.fromhex("58dc8cceab9549238cd90bea1316eca1"), 4)
ANONYMOUS = Binary(sha256(b"").digest())
PATTERNS = "killAllSessionsByPattern"


class Sessions:
    def __init__(self, name, database="contract"):
        self.model = Model("sessions-" + name, "sessions_" + name, database)
        self.collection = self.model.collection
        self.active = set()
        self.killed = set()
        self.owners = {}
        self.serial = 0

    def _admin(self, rule, command, expect):
        self.model.steps.append(Step(("wire.frame", "wire.body", rule),
                                     {**command, "$db": "admin"}, expect))

    def start(self):
        self.serial += 1
        name = "session" + str(self.serial)
        session = Ref(name, Kind.UUID)
        self.active.add(session)
        identifier = Contains({"id": Bind(name, Kind.UUID, fresh=True)})
        self._admin("session.start", {"startSession": 1}, ok(id=identifier, timeoutMinutes=Number(30)))
        return session

    def manage(self, command, *sessions):
        require(command in ("refreshSessions", "endSessions", "killSessions"), "session command")
        require(sessions and len(set(sessions)) == len(sessions), "distinct explicit session ids")
        for s in sessions:
            require(s in self.active or s == UNUSED, "unrecognized session")
        affected = [ref for ref, owner in self.owners.items() if owner in sessions]
        if command == "endSessions":
            require(not affected, "no immediate reclamation guarantee for expired sessions")
            self.active.difference_update(sessions)
        elif command == "killSessions":
            self._terminate(sessions)
        rule = {"refreshSessions": "session.refresh", "endSessions": "session.end",
                "killSessions": "session.kill"}[command]
        self._admin(rule, {command: [{"id": s} for s in sessions]}, ok())

    def _terminate(self, selected):
        selected = set(selected) & self.active
        for ref, owner in tuple(self.owners.items()):
            if owner in selected:
                del self.owners[ref]
                del self.model.state.live[ref.name]
                self.model.state.closed.add(ref.name)
        self.killed.update(selected)
        self.active.difference_update(selected)

    def terminate_all(self, command, *identifiers, complete=True):
        require(command in ("killAllSessions", PATTERNS), "session termination scope")
        require(not identifiers or command == PATTERNS, "UUID selectors need patterns")
        require(all(s in self.active or s == UNUSED for s in identifiers), "tracked UUID selectors")
        require(type(complete) is bool and (complete or identifiers), "a malformed selector must name a UUID")
        if not complete:
            self._admin("session.missing_uid", {command: [{"lsid": {"id": s}} for s in identifiers]}, fail(40414))
            step = self.model.steps[-1]
            self.model.steps[-1] = replace(step, review=SourceReview("session.pattern", ok()))
            return
        self._terminate(identifiers or self.active)
        patterns = [{"lsid": {"id": s, "uid": ANONYMOUS}} for s in identifiers]
        self._admin("session.full_pattern" if patterns else "session.every", {command: patterns}, ok())

    def terminate_owner(self, *sessions):
        require(sessions and set(sessions) == self.active, "check every session for this owner")
        owner = Ref("local_owner", Kind.BINARY)
        for pos, session in enumerate(sessions):
            uid = owner if pos else Bind(owner.name, owner.kind)
            row = Contains({"_id": Contains({"id": session, "uid": uid})})
            stages = [{"$listLocalSessions": {"allUsers": True}}, {"$match": {"_id.id": session}}]
            self._admin("session.cached", {"aggregate": 1, "pipeline": stages, "cursor": {}},
                        ok(cursor=Contains({"ns": NamespaceIn("admin"), "id": Long(0), "firstBatch": [row]})))
        self._terminate(sessions)
        self._admin("session.uid", {"killAllSessionsByPattern": [{"uid": owner}]}, ok())

    def issue(self, request, session=None):
        cmd = next(iter(request))
        require(cmd in ("insert", "find", "aggregate", "distinct", "getMore"), "ordinary session operations")
        require(session is None or session in self.active or session in self.killed, "unknown session")
        extra = {"lsid": {"id": session}} if session is not None else {}
        previous = request.get("getMore")
        if cmd == "getMore":
            require(previous in self.owners or (type(previous) is Ref and
                    previous.name in self.model.state.closed), "untracked continuation")
            if previous in self.owners and session != self.owners[previous]:
                require(request == {"getMore": previous, "collection": self.collection},
                        "isolate a session mismatch")
                body = {**request, **extra, "$db": self.model.database}
                self.model.steps.append(Step(("wire.frame", "wire.body", "session.owner"), body, fail()))
                self._release(previous)
                return None
        handle = self.model.issue(request)
        step = self.model.steps.pop()
        rules = list(step.rules)
        if cmd == "getMore" and previous in self.owners:
            del self.owners[previous]
            rules.append("session.owner")
        if session is not None:
            if session in self.killed:
                rules.append("session.reuse")
                self.killed.remove(session)
                self.active.add(session)
            rules.append("session.attach")
        if handle:
            self.owners[handle] = session
        self.model.steps.append(replace(step, rules=tuple(rules), request={**step.request, **extra}))
        return handle

    def _release(self, ref):
        # No assertion about whether a mismatched getMore disposed of the cursor.
        owner = self.owners.pop(ref)
        self.model.issue({"killCursors": self.collection, "cursors": [ref]})
        step = self.model.steps.pop()
        extra = {"lsid": {"id": owner}} if owner is not None else {}
        self.model.steps.append(replace(step, rules=("wire.frame", "wire.body", "session.cleanup"),
                                        request={**step.request, **extra}, expect=ok()))

    def finish(self):
        require(not self.active and not self.owners, "open sessions or cursors")
        return replace(self.model.finish(), profile="replica")


def histories():
    m = Sessions("lifecycle")
    c = m.collection
    a, b = m.start(), m.start()
    m.issue({"insert": c, "documents": seed()}, a)
    m.manage("refreshSessions", a, b)
    cur = m.issue({"find": c, "sort": {"_id": 1}, "batchSize": 2}, b)
    cur = m.issue({"getMore": cur, "collection": c, "batchSize": 2}, b)
    m.issue({"getMore": cur, "collection": c}, b)
    m.manage("endSessions", a, b)
    for cmd in ("refreshSessions", "endSessions", "killSessions"):
        m.manage(cmd, UNUSED)
    m.issue({"find": c, "sort": {"_id": 1}})
    yield m.finish()

    m = Sessions("ownership")
    c = m.collection
    a, b = m.start(), m.start()
    m.issue({"insert": c, "documents": seed()})
    for owner, other in ((a, None), (None, a), (b, a)):
        cur = m.issue({"find": c, "sort": {"_id": 1}, "batchSize": 2}, owner)
        m.issue({"getMore": cur, "collection": c}, other)
    m.manage("endSessions", a, b)
    yield m.finish()

    m = Sessions("terminate")
    c = m.collection
    a, b = m.start(), m.start()
    m.issue({"insert": c, "documents": seed()}, a)
    read = {"aggregate": c, "pipeline": [{"$sort": {"_id": 1}}], "cursor": {"batchSize": 2}}
    first, second = m.issue(read, a), m.issue(read, b)
    m.manage("killSessions", a)
    m.issue({"getMore": first, "collection": c}, a)
    m.issue({"getMore": second, "collection": c}, b)
    m.issue({"find": c, "sort": {"_id": 1}}, a)
    m.manage("endSessions", a, b)
    yield m.finish()

    for name, cmd, selective in (
        ("all", "killAllSessions", False),
        ("all_patterns", "killAllSessionsByPattern", False),
        ("uuid_patterns", PATTERNS, True),
        ("full_patterns", PATTERNS, True),
        ("uid", "killAllSessionsByPattern", False),
    ):
        m = Sessions(name)
        c = m.collection
        owners = [m.start() for _ in range(3)]
        m.issue({"insert": c, "documents": seed()}, owners[0])
        find = {"find": c, "sort": {"_id": 1}, "batchSize": 1}
        aggregate = {"aggregate": c, "pipeline": [{"$sort": {"_id": 1}}], "cursor": {"batchSize": 1}}
        cursors = [m.issue(find, owners[0]), m.issue(find, owners[1]), m.issue(aggregate, owners[2])]
        if name == "uid":
            m.terminate_owner(*owners)
        elif selective:
            m.terminate_all(cmd, owners[2], UNUSED, owners[0], complete=name == "full_patterns")
        else:
            m.terminate_all(cmd)
        for pos, (owner, handle) in enumerate(zip(owners, cursors)):
            m.issue({"getMore": handle, "collection": c}, owner)
            if name == "uuid_patterns" and pos != 1:
                step = m.model.steps[-1]
                m.model.steps[-1] = replace(step, rules=(*step.rules, "session.missing_uid"),
                                              review=SourceReview("session.pattern", fail(43)))
        m.issue({"find": c, "sort": {"_id": 1}}, owners[2])
        m.manage("endSessions", *owners)
        history = m.finish()
        # Local listings need a fresh cache epoch, established by STORE_INIT.
        yield replace(history, profile=replica.STORE) if name == "uid" else history


def clients():
    from .replica import simple_admin

    m = Sessions("all_driver")
    m.terminate_all("killAllSessionsByPattern")
    m.terminate_all("killAllSessions")
    yield simple_admin("session-termination", "client.session_scope", m.finish().steps)
    m = Sessions("uuid_driver")
    m.terminate_all(PATTERNS, UNUSED, complete=False)
    m.terminate_all(PATTERNS, UNUSED)
    malformed, valid = m.finish().steps
    # The monitor sees both literal selectors. The first call returns
    # false and still exposes the error document to the application.
    public = replace(malformed, expect=malformed.review.expect, review=None)
    plan = simple_admin("session-uuid", "client.session_selector", (public, valid))
    call, control = plan.steps
    failed = Contains({"success": False, "reply": malformed.expect, "error": Kind.NONEMPTY,
                       "events": call.expect.fields["events"]})
    first = ComparedCall.alongside(replace(call, expect=failed), "client.session_pattern", call.expect)
    yield replace(plan, steps=(first, control))
