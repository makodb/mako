"""Public libmongoc transaction state, local errors, events and readback."""

from copy import deepcopy
from dataclasses import replace
from enum import Enum

from .client import Client
from .histories import seed
from .session_client import SessionClient
from .terms import Contains, IfPresent, Kind, Long, Number, ok, require


class State(Enum):
    NONE = 0
    STARTING = 1
    IN_PROGRESS = 2
    COMMITTED = 3
    ABORTED = 4


class TransactionClient(SessionClient):
    def __init__(self, name, *, start=True):
        super().__init__("txn_" + name)
        if start:
            self.start(causalConsistency=False)
        self.state = State.NONE
        self.number = 0
        self.empty = False
        self.options = {}
        self.before = None

    def inspect(self):
        require(self.active is not None, "active session required")
        self.method("session_get_transaction_state", "client.txn_state", state=self.state.value)
        self.method("session_in_transaction", "client.txn_state",
                    inTransaction=self.state in (State.STARTING, State.IN_PROGRESS))

    def invalid(self, action, args=None):
        self.method("session_" + action + "_transaction", "client.txn_invalid", args, success=False,
                    error=Contains({"invalidState": True, "message": Kind.NONEMPTY}))

    def begin(self, *, level=None, w=1, timeout=None, max_commit=None):
        require(self.active is not None, "active session required")
        require(level in (None, "local", "majority", "snapshot"), "unsupported read level")
        require(w is None and timeout is None or type(w) is int and w in (0, 1) or w == "majority",
                "unsupported acknowledgment level")
        options = {} if w is None else {"w": w}
        if level:
            options["level"] = level
        for name, value in (("wtimeout", timeout), ("maxCommitTimeMS", max_commit)):
            if value is not None:
                require(type(value) is int and 0 < value < 2**31, "positive millisecond limit")
                options[name] = value
        if self.state in (State.STARTING, State.IN_PROGRESS):
            self.invalid("start", options)
            return
        self.number += 1
        if w == 0:
            self.invalid("start", options)
            return
        self.options = options
        self.before = deepcopy(self.data)
        self.state = State.STARTING
        self.empty = True
        self.method("session_start_transaction", "client.txn_begin", options)

    def _fields(self):
        return {"lsid": {"id": self.active}, "txnNumber": Long(self.number), "autocommit": False}

    def call(self, *args, **kwargs):
        if self.state not in (State.STARTING, State.IN_PROGRESS):
            super().call(*args, **kwargs)
            self.state = State.NONE
            return
        Client.call(self, *args, **kwargs)
        call = self.calls.pop()
        require(call.expect.fields["success"], "transaction error requires a separate transition")
        events = []
        rules = list(call.rules)
        for event in call.expect.fields["events"]:
            old = event["command"]
            fields = {**old.fields, **self._fields()}
            absent = [*old.absent, "writeConcern"]
            if self.state == State.STARTING:
                rules.append("client.txn_first")
                fields["startTransaction"] = True
                if "level" in self.options:
                    fields["readConcern"] = {"level": self.options["level"]}
                else:
                    absent.append("readConcern")
            else:
                absent.extend(["startTransaction", "readConcern"])
                if "client.txn_next" not in rules:
                    rules.append("client.txn_next")
            self.state = State.IN_PROGRESS
            self.empty = False
            events.append({**event, "command": Contains(fields, tuple(absent))})
        require(events, "a successful statement must issue a command")
        expect = Contains({**call.expect.fields, "events": events}, call.expect.absent)
        self.calls.append(replace(call, rules=tuple(rules), expect=expect,
                                  request={**call.request, "useSession": True}))

    def complete(self, commit):
        require(self.active and type(commit) is bool, "explicit session and terminal action required")
        action = "commit" if commit else "abort"
        if (self.state in (State.NONE, State.ABORTED)
                or (not commit and self.state == State.COMMITTED)):
            self.invalid(action)
            return
        api = "session_" + action + "_transaction"
        if self.empty:
            self.method(api, "client.txn_empty", **({"reply": {}} if commit else {}))
        else:
            repeated = self.state == State.COMMITTED
            key = action + "Transaction"
            wc = {"w": "majority" if repeated else self.options.get("w")}
            if "wtimeout" in self.options or repeated:
                wc["wtimeout"] = Number(self.options.get("wtimeout", 10000), True)
            fields = {key: 1, **self._fields(), "writeConcern": IfPresent({}) if wc["w"] is None else wc}
            absent = ["startTransaction", "readConcern"]
            if commit and "maxCommitTimeMS" in self.options:
                fields["maxTimeMS"] = Long(self.options["maxCommitTimeMS"])
            else:
                absent.append("maxTimeMS")
            event = {"name": key, "database": "admin", "command": Contains(fields, tuple(absent))}
            rule = "client.txn_repeat" if repeated else "client.txn_" + action
            self.method(api, rule, command=key, events=[event], **({"reply": ok()} if commit else {}))
        if not commit:
            self.data = self.before
        self.state = State.COMMITTED if commit else State.ABORTED

    def end(self):
        require(self.state not in (State.STARTING, State.IN_PROGRESS), "finish the transaction first")
        super().end()


def histories():
    c = TransactionClient("local")
    c.inspect()
    c.complete(True)
    c.complete(False)
    c.begin(w=0)
    c.inspect()
    c.begin()
    c.inspect()
    c.begin()
    c.complete(True)
    c.inspect()
    c.complete(True)
    c.complete(False)
    c.begin()
    c.complete(False)
    c.inspect()
    c.complete(False)
    c.complete(True)
    c.inspect()
    c.end()
    yield c.finish()

    for commit, timeout in ((True, None), (True, 5000), (False, 5000)):
        c = TransactionClient(f"{'commit' if commit else 'abort'}_{timeout}")
        c.insert(seed(), many=True)
        c.begin(level="snapshot", timeout=timeout, max_commit=20000)
        c.inspect()
        c.update({"_id": 1}, {"$inc": {"v": 5}})
        c.inspect()
        c.begin()
        c.insert([{"_id": 6}])
        c.delete({"_id": 4})
        c.find({}, sort={"_id": 1}, batchSize=2)
        c.complete(commit)
        c.inspect()
        if commit:
            c.complete(True)
            c.inspect()
        c.find({}, sort={"_id": 1})
        c.inspect()
        c.begin()
        c.find({}, sort={"_id": -1}, batchSize=3)
        c.complete(True)
        c.inspect()
        c.end()
        yield c.finish()
