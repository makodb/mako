"""At-most-once acknowledgment and accounting within the session lifetime."""

from copy import deepcopy
from dataclasses import replace

from .sessions import Sessions
from .terms import Bind, Contains, Increment, Kind, Long, Number, Ref, Step, ok, require


class Retry:
    def __init__(self, name):
        self.sessions = Sessions("retry_" + name)
        self.model = self.sessions.model
        self.collection = self.model.collection
        self.latest = {}
        self.counts = {"retriedCommandsCount": 0, "retriedStatementsCount": 0,
                       "transactionsCollectionWriteCount": 0}
        self.baseline = False

    def start(self):
        return self.sessions.start()

    def status(self):
        terms = {}
        for name, count in self.counts.items():
            terms[name] = Increment(Ref(name), count) if self.baseline else Bind(name, Kind.COUNTER)
        require(self.baseline or not any(self.counts.values()), "initial counters must precede writes")
        self.baseline = True
        self.model.steps.append(Step(("wire.body", "wire.frame", "retry.metrics"),
                                     {"serverStatus": 1, "$db": "admin"},
                                     ok(transactions=Contains(terms))))

    def write(self, session, request):
        require(session in self.sessions.active, "active session required")
        cmd = next(iter(request))
        require(cmd in ("insert", "update", "delete", "findAndModify"), "retryable command")
        require("writeConcern" not in request, "ordinary acknowledged writes only")
        if cmd in ("update", "delete"):
            items = request[cmd + "s"]
            require(len(items) == 1 and not items[0].get("multi") and items[0].get("limit", 1) == 1,
                    "single-row retry only")
        require(not self.baseline or cmd != "findAndModify", "atomic counters outside this scope")
        sequence = {"insert": "documents", "delete": "deletes", "update": "updates"}.get(cmd)
        trial = deepcopy(self.model)
        trial.issue(request, sequence=sequence)
        step = trial.steps.pop()
        result = step.expect.fields
        require(result["ok"] == Number(1) and "writeErrors" not in result, "success history only")
        if cmd in ("update", "delete"):
            require(result["n"].value == 1 and ("nModified" not in result or result["nModified"].value == 1),
                    "retry of an effective write only")
        if cmd == "findAndModify":
            require(result["lastErrorObject"].fields["n"].value == 1, "matching atomic write")
        number = self.latest[session].request["txnNumber"] + 1 if session in self.latest else 1
        body = {**step.request, "lsid": {"id": session}, "txnNumber": Long(number)}
        step = replace(step, request=body, rules=(*step.rules, "retry.first"))
        self.model.state = trial.state
        self.model.steps.append(step)
        self.latest[session] = step
        self.counts["transactionsCollectionWriteCount"] += 1

    def repeat(self, session):
        require(session in self.latest and session in self.sessions.active, "no committed write to retry")
        original = self.latest[session]
        rules = [k for k in original.rules if k.startswith("wire.")]
        rules.append("retry.repeat")
        if original.command == "findAndModify":
            rules.append("retry.image")
        self.model.steps.append(replace(original, rules=tuple(rules)))
        self.counts["retriedCommandsCount"] += 1
        self.counts["retriedStatementsCount"] += len(original.request.get("documents", [None]))

    def read(self):
        self.model.issue({"find": self.collection, "sort": {"_id": 1}})

    def finish(self):
        self.sessions.manage("endSessions", *self.latest)
        return replace(self.sessions.finish(), name=self.model.name.removeprefix("sessions-"))


def histories():
    m = Retry("single")
    c, a, b = m.collection, m.start(), m.start()
    m.status()
    m.write(a, {"insert": c, "documents": [{"_id": 1, "n": 0}]})
    m.repeat(a)
    m.status()
    for session, amount in ((a, 2), (b, 5)):
        m.write(session, {"update": c, "updates": [{"q": {"_id": 1}, "u": {"$inc": {"n": amount}}}]})
    m.repeat(a)
    m.repeat(b)
    m.read()
    m.write(b, {"delete": c, "deletes": [{"q": {"_id": 1}, "limit": 1}]})
    m.repeat(b)
    m.status()
    m.read()
    yield m.finish()

    for ordered in (True, False):
        m = Retry("batch_" + str(ordered))
        c, a = m.collection, m.start()
        m.status()
        m.write(a, {"insert": c, "documents": [{"_id": i} for i in (3, 1, 2)], "ordered": ordered})
        m.status()
        m.repeat(a)
        m.status()
        m.read()
        yield m.finish()

    m = Retry("images")
    c, s = m.collection, m.start()
    m.write(s, {"insert": c, "documents": [{"_id": 1, "n": 0}]})
    for after in (False, True):
        m.write(s, {"findAndModify": c, "query": {"_id": 1}, "new": after,
                    "update": {"$inc": {"n": 1}}})
        m.repeat(s)
        m.read()
    m.write(s, {"findAndModify": c, "query": {"_id": 1}, "remove": True})
    m.repeat(s)
    m.read()
    yield m.finish()
