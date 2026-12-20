"""Sequential logical sessions and cursor ownership on a fresh replica set."""

from dataclasses import replace

from .histories import seed
from .model import Model
from .terms import Binary, Bind, Contains, Kind, Number, Ref, Step, fail, ok, require


# A fixed valid v4 client ID for operations on an otherwise unused session.
UNUSED = Binary(bytes.fromhex("8057d8206c814d17a94f68613febd530"), 4)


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
        session = Ref(name)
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
            for ref in affected:
                del self.owners[ref]
                del self.model.state.live[ref.name]
                self.model.state.closed.add(ref.name)
            self.killed.update(self.active.intersection(sessions))
            self.active.difference_update(sessions)
        rule = {"refreshSessions": "session.refresh", "endSessions": "session.end",
                "killSessions": "session.kill"}[command]
        self._admin(rule, {command: [{"id": s} for s in sessions]}, ok())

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
