"""Sequential interleaving of transactions on a single writable member."""

from copy import deepcopy
from dataclasses import dataclass, field, replace

from .histories import seed
from .model import Model
from .sessions import Sessions
from .terms import Contains, Labels, Long, Number, Step, fail, ok, require


def transient(code, name):
    labels = Labels(("TransientTransactionError",), ("UnknownTransactionCommitResult",))
    return Contains({**fail(code).fields, "codeName": name, "errorLabels": labels})


@dataclass
class Pending:
    number: Long
    level: str | None
    snapshot: dict | None = None
    versions: dict = field(default_factory=dict)
    written: set = field(default_factory=set)
    disjoint: bool = False

    def fields(self, session):
        return {"lsid": {"id": session}, "txnNumber": self.number, "autocommit": False}


class Transactions:
    """One private snapshot per open transaction, acquired on its first statement."""

    def __init__(self, name, *, databases=None):
        self.sessions = Sessions("txn_" + name)
        self.databases = dict(databases or {})
        self.name = "transactions-" + name
        self.steps = self.sessions.model.steps
        self.committed = {}
        self.versions = {}
        self.numbers = {}
        self.pending = {}
        self.failed = {}
        self.handles = 0

    def session(self):
        return self.sessions.start()

    def begin(self, session, level=None):
        require(session in self.sessions.active and session not in self.pending
                and session not in self.failed, "session already busy")
        require(level in (None, "local", "majority", "snapshot"), "unsupported transaction read level")
        self.numbers[session] = self.numbers.get(session, 0) + 1
        self.pending[session] = Pending(Long(self.numbers[session]), level)

    def issue(self, request, session=None):
        cmd = next(iter(request))
        write = cmd in ("insert", "update", "delete", "findAndModify")
        require(write or cmd in ("find", "getMore", "aggregate"), "transaction CRUD only")
        name = request["collection"] if cmd == "getMore" else request[cmd]
        require(not {"writeConcern", "readConcern"}.intersection(request),
                "concerns belong to the transaction")
        tx = self.pending.get(session)
        require(session is None or tx, "transaction not started")
        source = self.committed
        if tx:
            if tx.snapshot is not None:
                source = tx.snapshot
            else:
                require(cmd != "getMore" and not any(s.live for s in source.values()),
                        "do not import an outside cursor into a transaction")
            require(name in source, "use an existing collection")
            require(not write or tx.snapshot is None or tx.versions[name] == self.versions[name],
                    "write on stale snapshot needs conflict semantics")
        if write:
            require(all(name not in t.written for t in self.pending.values() if t is not tx),
                    "overlapping writes require an explicit conflict rule")
        model = Model(self.name, name, self.databases.get(name, "contract"))
        if name in source:
            model.state = deepcopy(source[name])
        model.state.handles = self.handles
        # Collection-backed joins must use the same version as the
        # local statement, including earlier writes by this transaction.
        sources = None
        if cmd == "aggregate" and any("$lookup" in stage for stage in request["pipeline"]):
            sources = {other: list(state.data.values()) for other, state in source.items()
                       if self.databases.get(other, "contract") == model.database}
        handle = model.issue(request, sources=sources)
        step = model.steps[0]
        require(step.expect.fields["ok"] == Number(1) and "writeErrors" not in step.expect.fields,
                "statement error requires an abort rule")
        self.handles = model.state.handles
        rules = list(step.rules)
        if tx:
            params = tx.fields(session)
            if tx.snapshot is None:
                tx.snapshot = deepcopy(self.committed)
                tx.versions = dict(self.versions)
                params["startTransaction"] = True
                rules.append("txn.start")
                if tx.level:
                    params["readConcern"] = {"level": tx.level}
                    rules.append("txn.read_level")
            else:
                rules.append("txn.continue")
            if write:
                for other in self.pending.values():
                    if other is not tx and other.written:
                        other.disjoint = tx.disjoint = True
                if tx.disjoint:
                    rules.append("txn.disjoint")
                tx.written.add(name)
            else:
                rules.append("txn.private")
            tx.snapshot[name] = model.state
            step = replace(step, request={**step.request, **params})
        else:
            self.committed[name] = model.state
            if write:
                self.versions[name] = self.versions.get(name, 0) + 1
            else:
                rules.append("txn.outside")
        self.steps.append(replace(step, rules=tuple(rules)))
        return handle

    def conflict(self, session, name, key):
        """A competing insert or an update to a row changed since the first read."""
        tx = self.pending.get(session)
        require(tx and type(key) is int and name in self.committed, "transaction and row required")
        current = self.committed[name].data
        params = tx.fields(session)
        if tx.snapshot is None:
            require(not tx.level and key not in current and any(
                    name in t.written and key in t.snapshot[name].data for t in self.pending.values()),
                    "another transaction must own this uncommitted key")
            params["startTransaction"] = True
            cmd = {"insert": name, "documents": [{"_id": key, "source": "contender"}]}
            rule = "txn.conflict"
        else:
            require(name in tx.snapshot and not tx.written and not any(s.live for s in tx.snapshot.values()),
                    "read-only prior statements with no outstanding cursor required")
            old = tx.snapshot[name].data
            require(key in old and key in current and current[key] != old[key],
                    "row must have changed since the snapshot")
            cmd = {"update": name, "updates": [{"q": {"_id": key}, "u": {"$set": {"stale": True}}}]}
            rule = "txn.stale"
        body = {**cmd, **params, "$db": self.sessions.model.database}
        self.steps.append(Step(("wire.frame", "wire.body", rule), body, transient(112, "WriteConflict")))
        self.failed[session] = self.pending.pop(session)

    def end(self, session, commit, *, comment=None):
        if comment is not None:
            require(type(comment) is dict and session not in self.failed, "structured completion comment")
        if session in self.failed:
            require(commit is True, "only commit after a failed transaction in this domain")
            tx = self.failed.pop(session)
            body = {"commitTransaction": 1, **tx.fields(session),
                    "writeConcern": {"w": "majority"}, "$db": "admin"}
            self.steps.append(Step(("wire.frame", "wire.body", "txn.gone"), body,
                                   transient(251, "NoSuchTransaction")))
            return
        tx = self.pending.get(session)
        require(tx and tx.snapshot is not None and type(commit) is bool, "no active server transaction")
        require(not any(s.live for s in tx.snapshot.values()), "drain transaction cursors first")
        if commit:
            command, rule = "commitTransaction", "txn.commit"
            if tx.written:
                require(all(tx.versions[name] == self.versions[name] for name in tx.written), "stale writer")
                self.committed.update({name: tx.snapshot[name] for name in tx.written})
                for name in tx.written:
                    self.versions[name] += 1
        else:
            command, rule = "abortTransaction", "txn.abort"
        request = {command: 1, **tx.fields(session), "writeConcern": {"w": "majority"}, "$db": "admin"}
        rules = ("wire.frame", "wire.body", rule, "txn.write_level")
        if comment is not None:
            request["comment"] = deepcopy(comment)
            rules += ("txn.comment",)
        if commit and tx.disjoint:
            rules += ("txn.disjoint",)
        self.steps.append(Step(rules, request, ok()))
        del self.pending[session]

    def finish(self):
        require(not self.pending and not self.failed and not any(s.live for s in self.committed.values()),
                "unfinished work")
        self.sessions.manage("endSessions", *self.numbers)
        return replace(self.sessions.finish(), name=self.name)


def read(c):
    return {"find": c, "sort": {"_id": 1}}


def histories():
    for commit in (True, False):
        m = Transactions("commit" if commit else "abort")
        left, right = m.name + "_a", m.name + "_b"
        m.issue({"insert": left, "documents": seed()})
        m.issue({"insert": right, "documents": [{"_id": 1}, {"_id": 2}]})
        s = m.session()
        m.begin(s, "snapshot")
        m.issue({"update": left, "updates": [{"q": {"_id": 1}, "u": {"$inc": {"v": 15}}}]}, s)
        m.issue({"delete": left, "deletes": [{"q": {"_id": 2}, "limit": 1}]}, s)
        m.issue({"insert": right, "documents": [{"_id": 3}]}, s)
        m.issue({"findAndModify": right, "query": {"_id": 3},
                 "update": {"$set": {"changed": True}}, "new": True}, s)
        for name in (left, right):
            m.issue(read(name), s)
            m.issue(read(name))
        m.end(s, commit)
        for name in (left, right):
            m.issue(read(name))
        m.begin(s, "local")
        m.issue({"insert": left, "documents": [{"_id": 9}]}, s)
        m.end(s, not commit)
        m.issue(read(left))
        yield m.finish()

    m = Transactions("isolation")
    c = m.name
    m.issue({"insert": c, "documents": [{"_id": 1}]})
    a, b = m.session(), m.session()
    m.begin(a)
    m.begin(b)
    m.issue({"insert": c, "documents": [{"_id": 2}]}, a)
    m.issue(read(c), a)
    m.issue(read(c), b)
    m.issue(read(c))
    m.end(a, True)
    m.issue(read(c), b)
    m.issue(read(c))
    m.end(b, True)
    m.issue(read(c))
    yield m.finish()

    m = Transactions("cursor")
    c = m.name
    m.issue({"insert": c, "documents": seed()})
    s = m.session()
    for cmd, level in (({**read(c), "batchSize": 2}, "majority"),
                       ({"aggregate": c, "pipeline": [{"$sort": {"_id": -1}}],
                         "cursor": {"batchSize": 2}}, "snapshot")):
        m.begin(s, level)
        handle = m.issue(cmd, s)
        while handle:
            handle = m.issue({"getMore": handle, "collection": c, "batchSize": 2}, s)
        m.end(s, True)
    yield m.finish()

    m = Transactions("conflict")
    c = m.name
    m.issue({"insert": c, "documents": [{"_id": 0}]})
    a, b = m.session(), m.session()
    m.begin(a)
    m.issue({"insert": c, "documents": [{"_id": 1, "source": "owner"}]}, a)
    m.begin(b)
    m.conflict(b, c, 1)
    m.issue(read(c))
    m.end(a, True)
    m.end(b, True)
    m.issue(read(c))
    m.begin(b)
    m.issue({"insert": c, "documents": [{"_id": 2}]}, b)
    m.end(b, True)
    m.issue(read(c))
    yield m.finish()

    m = Transactions("stale")
    c = m.name
    m.issue({"insert": c, "documents": [{"_id": 1, "v": 0}]})
    a = m.session()
    m.begin(a, "snapshot")
    m.issue(read(c), a)
    m.issue({"update": c, "updates": [{"q": {"_id": 1}, "u": {"$set": {"v": 1}}}]})
    m.issue(read(c), a)
    m.conflict(a, c, 1)
    m.end(a, True)
    m.issue(read(c))
    yield m.finish()

    m = Transactions("disjoint")
    left, right = m.name + "_a", m.name + "_b"
    m.issue({"insert": left, "documents": [{"_id": 0}]})
    m.issue({"insert": right, "documents": [{"_id": 0}]})
    a, b = m.session(), m.session()
    for i, order in enumerate(((b, a), (a, b)), 1):
        m.begin(a)
        m.begin(b)
        m.issue({"insert": left, "documents": [{"_id": i}]}, a)
        m.issue({"insert": right, "documents": [{"_id": i}]}, b)
        m.issue(read(left), b)
        m.issue(read(right), a)
        for session in order:
            m.end(session, True)
            m.issue(read(left))
            m.issue(read(right))
    m.begin(a)
    m.issue(read(left), a)
    m.issue({"insert": right, "documents": [{"_id": 9}]})
    m.issue({"insert": left, "documents": [{"_id": 9}]}, a)
    m.end(a, True)
    m.issue(read(left))
    m.issue(read(right))
    yield m.finish()
