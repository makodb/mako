"""A global replica write barrier with distinct controller, writer and bypass grants."""

from copy import deepcopy
from dataclasses import replace

from . import replica
from .client import Call, Client, ClientHistory, ComparedCall
from .secure import Access, SHA256
from .terms import Contains, FreshPassword, History, Kind, Long, Number, SourceReview, Step, TextIncludes, fail, ok, require


COMMAND = "setUserWriteBlockMode"
BYPASS = "bypassWriteBlockingMode"
DEFAULT = "Unspecified"
MIGRATION = "ClusterToClusterMigrationInProgress"
DISK = "DiskUseThresholdExceeded"
CONTROLLER, WRITER, OVERRIDE = 0, 1, 2


class Barrier:
    def __init__(self):
        self.reason = None

    def transition(self, enabled, reason=None, *, permitted=True):
        require(type(enabled) is bool and (reason is None or type(reason) is str),
                "boolean switch with optional reason")
        command = {COMMAND: 1, "global": enabled, "$db": "admin"}
        if reason is not None:
            command["reason"] = reason
        new = DEFAULT if reason is None else reason
        if not permitted:
            return command, fail(13), "privilege"
        if new not in (DEFAULT, MIGRATION, DISK):
            return command, fail(), "reason"
        if self.reason and self.reason != new:
            issue = Contains({"ok": Number(0), "code": Number(20, True),
                              "errmsg": TextIncludes((self.reason, new))})
            return command, issue, "conflict" if enabled else "mismatch"
        require(enabled != (self.reason is not None), "one transition at a time")
        self.reason = new if enabled else None
        return command, ok(), "change"


def histories():
    for name, operations in (
        ("default", [(True, None), (False, None)]),
        ("reason", [(True, DISK), (False, None), (False, DISK),
                    (True, MIGRATION), (False, None), (False, MIGRATION)]),
        ("explicit", [(True, DISK), (False, DISK), (True, MIGRATION), (False, MIGRATION)]),
        ("conflict", [(True, DISK), (True, MIGRATION), (False, None), (False, MIGRATION), (False, DISK)]),
        ("implicit", [(True, None), (True, DISK), (False, None)]),
        ("invalid", [(True, "Other"), (True, None), (False, None)]),
    ):
        state, steps = Barrier(), []
        for enabled, reason in operations:
            request, result, rule = state.transition(enabled, reason)
            review = SourceReview("block.release", ok()) if rule == "mismatch" and reason is None else None
            steps.append(Step(("wire.frame", "wire.body", "block." + rule), request, result, review=review))
        require(state.reason is None, "release each successful block")
        yield History("block_" + name, tuple(steps), "replica")


class Application(Access):
    def __init__(self):
        super().__init__(replica=True)
        self.barrier = Barrier()
        self.documents = Client("blocked")
        self.documents.collection = "reports"
        self.bootstrap()
        users = self.accounts
        roles = users.roles
        ordinary = roles.resource("reports", "find", "insert", "update", "remove")
        self.administer(roles.write, "createRole", "contribute", roles=[], privileges=[ordinary])
        self.administer(users.create, "writer", roles=["contribute"])
        for name, action in (("controller", COMMAND), ("override", BYPASS)):
            grants = [{"resource": {"cluster": True}, "actions": [action]}]
            if action == BYPASS:
                grants.append(ordinary)
            self.send("client.block_grant", "admin", {"createRole": name, "roles": [], "privileges": grants}, ok())
            self.send("client.block_grant", "admin", {"createUser": name, "pwd": FreshPassword(),
                      "mechanisms": [SHA256], "roles": [name]}, ok())
        self.connect("writer", slot=WRITER)
        for slot, name in ((OVERRIDE, "override"), (CONTROLLER, "controller")):
            self.login("admin", name, slot)
            identity = Contains({"authenticatedUsers": [{"user": name, "db": "admin"}],
                                 "authenticatedUserRoles": [{"role": name, "db": "admin"}]},
                                ("authenticatedUserPrivileges",))
            self.send("client.secure_identity", "admin", {"connectionStatus": 1}, ok(authInfo=identity))

    def change(self, enabled, reason=None, *, slot=CONTROLLER):
        self.slot = slot
        body, reply, status = self.barrier.transition(enabled, reason, permitted=slot == CONTROLLER)
        database = body.pop("$db")
        self.send("client.block_" + status, database, body, reply, allowed=status == "change")
        if status == "mismatch" and reason is None:
            self.calls[-1] = ComparedCall.alongside(self.calls[-1], "client.block_release",
                                                    Contains({"success": True, "reply": ok()}, ("error",)))

    def read(self):
        self.slot = WRITER
        db = self.accounts.database
        rows = [self.documents.data[key] for key in sorted(self.documents.data)]
        cursor = Contains({"id": Long(0), "ns": db + ".reports", "firstBatch": rows})
        self.send("client.block_read", db, {"find": "reports", "sort": {"_id": 1}}, ok(cursor=cursor))

    def write(self, method, identity, *, slot=WRITER):
        require(slot in (WRITER, OVERRIDE), "writer account")
        self.slot = slot
        candidate = deepcopy(self.documents)
        key = {"_id": identity}
        if method == "insert":
            candidate.insert([key])
        elif method == "update":
            candidate.update(key, {"$inc": {"value": 1}})
        else:
            require(method == "delete", "single document mutation")
            candidate.delete(key)
        call = candidate.calls.pop()
        db = self.accounts.database
        event, = call.expect.fields["events"]
        monitored = [{**event, "database": db}]
        request = {**call.request, "database": db}
        if self.barrier.reason and slot != OVERRIDE:
            expected = Contains({"success": False, "events": monitored,
                                 "error": Contains({"domain": "server", "code": 371, "message": Kind.NONEMPTY})})
            self.record(Call(("client.block_write", "client.monitor"), method, request, expected))
        else:
            self.documents = candidate
            expected = replace(call.expect, fields={**call.expect.fields, "events": monitored})
            rules = (*call.rules, "client.block_bypass") if self.barrier.reason else call.rules
            self.record(replace(call, request=request, expect=expected, rules=rules))
        self.read()

    def finish(self, name):
        require(not self.barrier.reason, "release this deployment's write barrier")
        return ClientHistory("driver-block-" + name, tuple(self.calls), replica.SECURE)


def clients():
    for method in ("insert", "update", "delete"):
        app = Application()
        app.write("insert", 1)
        app.change(True)
        key = 2 if method == "insert" else 1
        app.write(method, key)
        app.change(False)
        app.write(method, key)
        yield app.finish(method)
    app = Application()
    app.change(True, slot=WRITER)
    app.write("insert", 1)
    app.change(True)
    app.change(False, slot=OVERRIDE)
    app.write("insert", 2, slot=OVERRIDE)
    app.write("insert", 3)
    app.change(False)
    app.write("insert", 3)
    yield app.finish("permissions")
    app = Application()
    app.write("insert", 1)
    app.change(True, MIGRATION)
    app.change(True, DISK)
    app.write("update", 1)
    app.change(False)
    app.write("update", 1)
    app.change(False, DISK)
    app.write("update", 1)
    app.change(False, MIGRATION)
    app.write("update", 1)
    yield app.finish("conflict")
    app = Application()
    app.write("insert", 1)
    app.change(True, DISK)
    app.write("delete", 1)
    app.change(False, DISK)
    app.write("delete", 1)
    yield app.finish("explicit")
