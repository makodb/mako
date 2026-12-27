"""libmongoc transaction/session setting ownership and effective options."""

from dataclasses import replace

from .client import Call
from .client_settings import Settings, local
from .session_client import SessionClient
from .stable_client import annotate
from .terms import Bind, Contains, Kind, Long, Ref, TextIncludes, Timestamp, require
from .transaction_client import TransactionClient


READ = "read_concern"
WRITE = "write_concern"
PREFS = "read_prefs"
LIMIT = "max_commit_time_ms"
DEFAULT = {READ: None, WRITE: None, PREFS: None, LIMIT: Long(0)}


def overlay(base, options):
    return {**base, **{k: v for k, v in options.items() if v != DEFAULT[k]}}


class Handle:
    def __init__(self, calls, slot=0, source=None):
        self.calls = calls
        self.slot = slot
        self.live = True
        if source is None:
            self.record("new")
        else:
            require(source.slot == 0 and slot == 1 and source.calls is calls, "clone into second slot")
            source.record("clone")

    def record(self, action, args=None, rule=None, **out):
        require(self.live, "option is live")
        self.calls.append(local(self.prefix + action, rule or self.rule, args, slot=self.slot, **out))

    def destroy(self):
        self.record("destroy")
        self.live = False


class Transaction(Handle):
    prefix = "transaction_opts_"
    rule = "txn_option"

    def __init__(self, calls, slot=0, source=None):
        super().__init__(calls, slot, source)
        self.options = dict(DEFAULT if source is None else source.options)

    def set(self, key, value):
        if key == LIMIT:
            require(type(value) is int and value >= 0, "nonnegative commit limit")
            value = Long(value)
        elif key == READ:
            require(value in ("local", "majority", "snapshot"), "known read level")
        elif key == WRITE:
            require(type(value) is int and value in (0, 1, 2), "numeric acknowledgment")
        else:
            require(key == PREFS and value in ("primary", "secondary", "nearest"), "known read mode")
        self.record("set_" + key, {"mode" if key == PREFS else "input": value})
        self.options[key] = value

    def inspect(self):
        for key, value in self.options.items():
            self.record("get_" + key, value=value)


class Session(Handle):
    prefix = "session_opts_"
    rule = "session_option"

    def __init__(self, calls, slot=0, source=None):
        super().__init__(calls, slot, source)
        self.defaults = dict(DEFAULT if source is None else source.defaults)
        self.snapshot = False if source is None else source.snapshot
        self.explicit = None if source is None else source.explicit
        self.time = None if source is None else source.time

    @property
    def causal(self):
        return not self.snapshot if self.explicit is None else self.explicit

    def configure(self, key, value):
        if key == "snapshot_time":
            require(type(value) is Timestamp, "logical time")
            self.record("set_snapshot_time", {"input": value})
            self.time = value
        else:
            require(key in ("snapshot", "causal_consistency") and type(value) is bool, "known flag")
            self.record("set_" + key, {"input": value})
            if key == "snapshot":
                self.snapshot = value
            else:
                self.explicit = value

    def install(self, txn):
        require(txn.live and self.calls is txn.calls, "transaction options from this schedule")
        self.record("set_default_transaction_opts", {"transactionSlot": txn.slot}, "session_defaults")
        self.defaults = overlay(self.defaults, txn.options)

    def inspect(self):
        self.record("get_snapshot", value=self.snapshot)
        self.record("get_causal_consistency", value=self.causal)
        self.record("get_snapshot_time", success=self.time is not None, value=self.time)
        self.record("get_default_transaction_opts", rule="session_defaults", value=self.defaults)

    def start(self, c):
        require(self.live and self.calls is c.calls and c.active is None, "fresh client session")
        args = {"sessionSlot": self.slot}
        if self.snapshot and self.causal or self.time is not None and not self.snapshot:
            rule = "client.session_conflict" if self.snapshot else "client.session_time_input"
            c.method("start_session", rule, args, success=False,
                     error=Contains({"sessionFailure": True, "message": Kind.NONEMPTY}))
            return
        c.start(causalConsistency=self.causal, snapshot=self.snapshot)
        start = c.calls[-2]
        c.calls[-2] = replace(start, rules=(*start.rules, "client.session_identity"),
                              request={"api": start.request["api"], **args})
        c.method("session_get_client", "client.session_identity", sameClient=True)
        c.method("session_get_opts", "client.session_identity", snapshot=self.snapshot, causal=self.causal)
        c.method("session_get_dirty", "client.session_identity", value=False)
        c.method("session_get_server_id", "client.session_identity", value=Long(0))
        for identifier in (Bind("handle", Kind.INT64), Ref("handle")):
            c.method("session_append", "client.session_identity", {"input": {"hint": "_id_"}},
                     value={"hint": "_id_", "sessionId": identifier})
        if self.time is not None:
            c.method("session_get_snapshot_time", "client.session_time_input", time=self.time)


def configure_transaction(txn):
    for key, value in ((READ, "majority"), (PREFS, "primary"), (WRITE, 1), (LIMIT, 30000)):
        txn.set(key, value)


def transactions():
    calls = []
    first = Transaction(calls)
    first.inspect()
    configure_transaction(first)
    first.set(LIMIT, 2**40 + 7)
    first.inspect()
    second = Transaction(calls, 1, first)
    for key, value in ((READ, "local"), (WRITE, 0), (PREFS, "nearest"), (LIMIT, 0)):
        first.set(key, value)
        first.inspect()
    first.destroy()
    second.inspect()
    second.destroy()
    return Settings("driver-transaction-options", tuple(calls))


def sessions():
    calls = []
    s = Session(calls)
    s.inspect()
    s.configure("snapshot", True)
    s.inspect()
    s.configure("snapshot_time", Timestamp(2**64 - 1))
    first = Transaction(calls)
    configure_transaction(first)
    s.install(first)
    first.set(WRITE, 2)
    first.destroy()
    s.inspect()
    clone = Session(calls, 1, s)
    second = Transaction(calls, 1)
    second.set(READ, "snapshot")
    s.install(second)
    second.destroy()
    s.configure("snapshot_time", Timestamp(0))
    s.configure("snapshot", False)
    s.inspect()
    for causal in (False, True):
        s.configure("causal_consistency", causal)
        s.configure("snapshot", causal)
        s.inspect()
    s.destroy()
    clone.inspect()
    clone.configure("snapshot", False)
    clone.inspect()
    clone.destroy()
    return Settings("driver-session-options", tuple(calls))


def finish(c):
    plan = c.finish()
    return Settings(plan.name, tuple(annotate(s, None) for s in plan.steps), profile=plan.profile)


def snapshot():
    c = SessionClient("configured_snapshot")
    s = Session(c.calls)
    time = Timestamp((1710000000 << 32) + 4)
    s.configure("snapshot_time", time)
    s.start(c)
    s.configure("snapshot", True)
    s.configure("causal_consistency", True)
    s.start(c)
    s.configure("causal_consistency", False)
    s.start(c)
    s.configure("snapshot_time", Timestamp(1))
    s.destroy()
    c.method("session_get_snapshot_time", "client.session_time_input", time=time)
    c.end()
    return finish(c)


def current(c, options=None):
    result = Contains({"success": True, "events": [], "value": options}, ("error",))
    c.calls.append(Call(("client.transaction_inherit",), None,
                        {"api": "mongoc_session_opts_get_transaction_opts"}, result))


def inheritance():
    c = TransactionClient("defaults", start=False)
    s = Session(c.calls)
    s.configure("causal_consistency", False)
    t = Transaction(c.calls)
    configure_transaction(t)
    s.install(t)
    t.destroy()
    defaults = dict(s.defaults)
    s.start(c)
    s.configure("causal_consistency", True)
    s.destroy()
    c.method("session_get_opts", "client.session_identity", snapshot=False, causal=False)
    current(c)
    c.insert([{"_id": 1}])
    for index, override in enumerate((False, True, False)):
        slot = None
        effective = defaults
        if override:
            extra = Transaction(c.calls, 1)
            extra.set(READ, "local")
            extra.set(LIMIT, 45000)
            effective = overlay(defaults, extra.options)
            slot = extra.slot
        c.begin(level=effective[READ], w=effective[WRITE], max_commit=int(effective[LIMIT]))
        begin = c.calls[-1]
        c.calls[-1] = replace(begin, rules=(*begin.rules, "client.transaction_inherit"),
                              request={"api": begin.request["api"], "transactionSlot": slot})
        if override:
            extra.set(LIMIT, 0)
            extra.destroy()
        current(c, effective)
        c.insert([{"_id": 2 + index}])
        current(c, effective)
        c.complete(index < 2)
        current(c)
    c.find({}, sort={"_id": 1})
    c.end()
    return finish(c)


def snapshot_error(number):
    """Literal inputs and client errors for the three applicable snapshot prose tests."""
    require(number in (1, 21, 22), "snapshot prose case")
    c = SessionClient("session_prose_" + str(number))
    opts = Session(c.calls)
    if number == 1:
        opts.configure("causal_consistency", True)
    opts.configure("snapshot", number == 1)
    if number == 21:
        opts.configure("snapshot_time", Timestamp(1 << 32))
    method = "start_session"
    args = {"sessionSlot": opts.slot}
    if number == 22:
        opts.start(c)
        method = "session_get_snapshot_time"
        args = {}
    messages = {
        1: "Only one of causal consistency and snapshot can be enabled.",
        21: "Cannot set snapshotTime unless snapshot is enabled.",
        22: "Cannot get snapshotTime on a non-snapshot session",
    }
    error = Contains({"sessionFailure": True, "message": TextIncludes((messages[number],))})
    c.method(method, "client.session_prose_" + str(number), args, success=False, error=error)
    if number == 22:
        last = c.calls[-1]
        c.calls[-1] = replace(last, expect=replace(last.expect, absent=("time",)))
        c.end()
    opts.destroy()
    return finish(c)


def histories():
    return [transactions(), sessions(), snapshot(), inheritance(), *(snapshot_error(n) for n in (1, 21, 22))]
