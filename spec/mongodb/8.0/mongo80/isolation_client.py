"""Compare causal and noncausal C sessions at the same two replication barriers."""

from dataclasses import dataclass, replace

from . import defaults, primary_catchup, read_isolation, replica, voters
from .causal import Clock
from .client import Call, ClientHistory
from .session_client import SessionClient
from .terms import Bind, Contains, Kind, Long, Number, Ref, TimeFloor, fail, require


SET = "client.lag_default"
WRITE = "client.lag_write"
WAIT = "client.lag_wait"
VISIBLE = "client.lag_visible"
SESSION = "client.lag_clock"


@dataclass(frozen=True)
class Program(ClientHistory):
    """One C process and one private replica set for the entire session history."""


@dataclass(frozen=True)
class Controlled(Call):
    before: tuple[primary_catchup.Fixture, ...]


def control(call, paused):
    require(type(call) is Call and type(paused) is bool, "one private replication transition")
    roles = voters.ROLES[1:]
    before = (tuple(c for role in roles for c in primary_catchup.pause(role)) if paused
              else tuple(primary_catchup.resume(role) for role in roles))
    return Controlled(**vars(call), before=before)


def settings():
    d = defaults.Defaults("session")
    d.set(read={"level": "majority"}, majority=True)
    step, = d.model.steps
    cmd = dict(step.request)
    db = cmd.pop("$db")
    call = {"api": "mongoc_client_command_simple", "database": db, "command": cmd}
    event = {"name": step.command, "database": db, "command": Contains(cmd, ("readConcern",))}
    reply = Contains({"events": [event], "success": True, "reply": step.expect}, ("error",))
    return Call((SET, "client.monitor"), step.command, call, reply)


class Reader(SessionClient):
    def __init__(self, causal):
        require(type(causal) is bool, "explicit causal consistency flag")
        super().__init__("lag_causal" if causal else "lag_noncausal")
        self.enabled = causal
        self.clock = Clock()
        self.samples = 0

    def write(self, document, *, pause=False):
        self.insert([document])
        call = self.calls.pop()
        concern = {"w": 1 if pause else 3, "wtimeout": 15000}
        request = {**call.request, "opts": {"writeConcern": concern}}
        fields = dict(call.expect.fields)
        event, = fields["events"]
        cmd = event["command"]
        sent = Contains({**concern, "wtimeout": Long(concern["wtimeout"])})
        fields["events"] = [{**event, "command": Contains({**cmd.fields, "writeConcern": sent},
                                                         (*cmd.absent, "readConcern"))}]
        rules = (*call.rules, WRITE)
        if pause:
            require(self.clock.operation is None, "first write on the measured session")
            request["observeTimes"] = True
            fields["clocks"] = [self.clock.observe()]
            rules += ("client.clock_reply",)
        issued = replace(call, rules=rules, request=request, expect=Contains(fields, call.expect.absent))
        self.calls.append(control(issued, True) if pause else issued)
        if pause:
            self.method("session_get_operation_time", SESSION, operationTime=self.clock.operation)

    def read(self, name, level, *, paused, release=False):
        require(name in ("find", "aggregate") and level in (None, "majority", "local"), "modeled cursor read")
        require(not release or not paused and self.enabled, "resume on a causal read")
        wait = paused and self.enabled and level != "local"
        limit = 1500 if wait else 15000
        args = {"opts": {"maxTimeMS": limit}}
        cmd = {name: self.collection, "maxTimeMS": Number(limit, True)}
        if name == "find":
            args.update(filter={})
            args["opts"]["sort"] = {"_id": 1}
            cmd.update(filter={}, sort={"_id": 1})
        else:
            args["pipeline"] = [{"$sort": {"_id": 1}}]
            cmd.update(pipeline=args["pipeline"], cursor={})
        if level:
            args["collectionReadConcern"] = level
        require(self.clock.operation is not None, "read follows acknowledged write")
        rc = self.clock.concern(level=level, enabled=self.enabled)
        cmd.update(rc)
        absent = () if rc else ("readConcern",)
        if wait:
            err = Contains({**fail(50).fields, "codeName": "MaxTimeMSExpired"}, ("cursor",))
            result = {"rows": [], "errorReply": err,
                      "error": Contains({"domain": "server", "code": 50, "message": Kind.NONEMPTY})}
        else:
            rows = read_isolation.BEFORE if paused and level != "local" else read_isolation.AFTER
            result = {"rows": rows}
        api = "find_with_opts" if name == "find" else name
        self.call(api, args, (WAIT if wait else VISIBLE, "client.causal" if self.enabled else "client.noncausal"),
                  [cmd], success=not wait, absent=absent, **result)
        if release:
            self.calls.append(control(self.calls.pop(), False))
        self.samples += 1
        saved = Bind("observedTime" + str(self.samples), TimeFloor(self.clock.operation))
        self.method("session_get_operation_time", SESSION, operationTime=saved)
        self.clock.operation = Ref(saved.name)

    def plan(self):
        self.calls.append(settings())
        # Use a different explicit session for setup to leave the measured clock empty.
        self.start(causalConsistency=False)
        self.write(read_isolation.BEFORE[0])
        self.end()
        self.start(causalConsistency=self.enabled)
        self.write(read_isolation.AFTER[1], pause=True)
        for level in (None, "majority", "local"):
            for name in ("find", "aggregate"):
                self.read(name, level, paused=True)
        if self.enabled:
            self.read("find", None, paused=False, release=True)
            self.read("aggregate", "majority", paused=False)
        self.end()
        if not self.enabled:
            self.calls.append(control(self.calls.pop(), False))
        self.start(causalConsistency=False)
        self.write(read_isolation.FINAL[2])
        self.call("find_with_opts", {"filter": {}, "opts": {"sort": {"_id": 1}}, "collectionReadConcern": "local"},
                  (VISIBLE, "client.noncausal"), [{"find": self.collection, "filter": {}, "sort": {"_id": 1},
                                                   "readConcern": {"level": "local"}}], rows=read_isolation.FINAL)
        self.end()
        client = self.finish()
        return Program(client.name, client.steps, replica.VOTERS)


def histories():
    return [Reader(mode).plan() for mode in (True, False)]
