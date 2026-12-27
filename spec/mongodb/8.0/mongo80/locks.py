"""Standalone fsync lock counter and the write barrier it controls."""

from dataclasses import replace

from .client import simple_commands
from .model import Model
from .terms import Contains, Elements, History, Kind, Number, OneOf, SourceReview, Step, fail, ok, require


def admin(rule, command, result):
    return Step(("wire.frame", "wire.body", rule), {**command, "$db": "admin"}, result)


class Barrier:
    def __init__(self, name):
        self.model = Model("locks_" + name, "reports", "backup")
        self.depth = 0

    def finish(self):
        require(self.depth == 0, "release every backup lock")
        return self.model.finish()

    def acquire(self, timed=False):
        require(type(timed) is bool, "fixed acquisition options")
        self.depth += 1
        cmd = {"fsync": 1, "lock": True, "comment": {"backup": self.depth}}
        if timed:
            cmd["fsyncLockAcquisitionTimeoutMillis"] = 5000
        self.model.steps.append(admin("backup.timed" if timed else "backup.acquire", cmd,
                                      ok(lockCount=Number(self.depth, True))))

    def release(self):
        require(self.depth > 0, "no lock to release")
        self.depth -= 1
        self.model.steps.append(admin("backup.release", {"fsyncUnlock": 1, "comment": ["backup", self.depth]},
                                      ok(info=Kind.NONEMPTY, lockCount=Number(self.depth, True))))

    def status(self):
        rows = Elements(Kind.DOCUMENT)
        if self.depth:
            reply = ok(inprog=rows, fsyncLock=True, info=Kind.NONEMPTY)
        else:
            reply = ok(inprog=rows)
            reply = replace(reply, absent=(*reply.absent, "fsyncLock", "info"))
        self.model.steps.append(admin("backup.observe", {"currentOp": 1}, reply))

    def insert(self, value):
        cmd = {"insert": self.model.collection, "documents": [{"_id": value}]}
        if not self.depth:
            return self.model.issue(cmd)
        # The timeout limits only this request. No write transition can
        # run and no other actor in this history can release the barrier.
        cmd.update({"maxTimeMS": 100, "$db": self.model.database})
        error = Contains({"index": Number(0, True), "code": Number(50, True), "errmsg": Kind.NONEMPTY})
        item = Contains({"ok": Number(1), "n": Number(0, True), "writeErrors": [error]},
                        ("writeConcernError",))
        self.model.steps.append(Step(("wire.frame", "wire.body", "backup.blocked"), cmd,
                                     OneOf((fail(50), item))))

    def read(self):
        self.model.issue({"find": self.model.collection, "filter": {}, "sort": {"_id": 1}})
        if self.depth:
            step = self.model.steps[-1]
            self.model.steps[-1] = replace(step, rules=(*step.rules, "backup.read"))


def counts(name="counts"):
    b = Barrier(name)
    b.acquire()
    b.acquire()
    b.release()
    b.release()
    return b.finish()


def histories():
    yield counts()
    b = Barrier("timed")
    b.acquire(timed=True)
    b.release()
    yield b.finish()
    b = Barrier("state")
    b.status()
    for transition in (b.acquire, b.acquire, b.release, b.release):
        transition()
        b.status()
    yield b.finish()
    b = Barrier("writes")
    b.insert(1)
    b.acquire()
    b.acquire()
    b.read()
    b.insert(2)
    b.release()
    b.insert(3)
    b.read()
    b.release()
    b.read()
    b.insert(4)
    b.read()
    yield b.finish()
    query = {"currentOp": 1, "ns": "absent.unused", "comment": {"snapshot": 1}}
    yield History("locks_filters", (
        admin("backup.filter", query, ok(inprog=[])),
        admin("backup.filter", {**query, "$ownOps": True}, ok(inprog=[])),
        Step(("wire.frame", "wire.body", "backup.scope"), {"currentOp": 1, "$db": "backup"}, fail()),
    ))
    all_ops = {"currentOp": 1, "$all": True}
    result = ok(inprog=Elements(Kind.DOCUMENT, minimum=1))
    def empty(**filters):
        step = admin("backup.all_filtered", {**all_ops, **filters}, ok(inprog=[]))
        return replace(step, review=SourceReview("backup.all", result))

    commands = Elements(Contains({"op": "command"}), minimum=1)
    yield History("locks_all", (
        admin("backup.inventory", all_ops, result),
        empty(ns=query["ns"]),
        empty(op="insert"),
        admin("backup.all_filtered", {**all_ops, "op": "command"}, ok(inprog=commands)),
        admin("backup.all_filtered", {**all_ops, "$ownOps": True, "op": "insert"}, ok(inprog=[])),
        admin("backup.inventory", all_ops, result),
    ))


def clients():
    yield simple_commands("locks", "client.backup", counts("driver").steps)
