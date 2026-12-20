"""Explicit and implicit libmongoc sessions on the single-member profile."""

from dataclasses import replace

from .client import Call, Client
from .histories import seed
from .terms import Bind, Contains, Kind, Ref, require


class SessionClient(Client):
    def __init__(self, name):
        super().__init__(name)
        self.active = None

    def method(self, api, rule, args=None, *, success=True, events=None, command=None, **result):
        expected = Contains({"success": success, "events": events or [], **result},
                            ("error",) if success else ())
        rules = (rule, "client.monitor") if events else (rule,)
        self.calls.append(Call(rules, command, {"api": "mongoc_client_" + api, **(args or {})}, expected))

    def start(self, **opts):
        require(self.active is None, "destroy the previous client session first")
        require(set(opts) <= {"causalConsistency", "snapshot"}
                and all(type(v) is bool for v in opts.values()), "unknown session options")
        if opts.get("snapshot") and opts.get("causalConsistency"):
            self.method("start_session", "client.session_conflict", opts, success=False,
                        error=Contains({"sessionFailure": True, "message": Kind.NONEMPTY}))
            return
        self.method("start_session", "client.session_start", opts)
        self.active = Ref("explicit" + str(len(self.calls)))
        self.method("session_get_lsid", "client.session_id", lsid={"id": Bind(self.active.name, Kind.UUID4)})

    def end(self):
        require(self.active is not None, "no session to destroy")
        self.method("session_destroy", "client.session_end")
        self.active = None

    def call(self, *args, **kwargs):
        super().call(*args, **kwargs)
        call = self.calls.pop()
        explicit = self.active is not None
        identifier = self.active or Ref("implicit" + str(len(self.calls)))
        events = []
        for event in call.expect.fields["events"]:
            old = event["command"]
            value = identifier if explicit or events else Bind(identifier.name, Kind.UUID4)
            cmd = Contains({**old.fields, "lsid": {"id": value}}, (*old.absent, "txnNumber"))
            events.append({**event, "command": cmd})
        require(events, "expected an acknowledged session operation")
        rules = [*call.rules, "client.explicit" if explicit else "client.implicit"]
        if len(events) > 1:
            rules.append("client.session_more")
        expect = Contains({**call.expect.fields, "events": events}, call.expect.absent)
        request = {**call.request, "useSession": True} if explicit else call.request
        self.calls.append(replace(call, request=request, rules=tuple(rules), expect=expect))

    def invalid_write(self):
        require(self.active is not None, "explicit session required")
        args = {"document": {"_id": 7}, "useSession": True, "opts": {"writeConcern": {"w": 0}}}
        super().call("insert_one", args, ("client.session_unack",), [], local_command="insert",
                     success=False, error=Contains({"domain": "command", "invalidArgument": True,
                                                    "message": Kind.NONEMPTY}))

    def finish(self):
        require(self.active is None, "active session at end of history")
        return replace(super().finish(), profile="replica")


def histories():
    for explicit in (True, False):
        c = SessionClient("session_explicit" if explicit else "session_implicit")
        if explicit:
            c.start(causalConsistency=False)
        c.insert(seed(), many=True)
        c.find({}, sort={"_id": 1}, batchSize=2)
        c.update({"_id": 2}, {"$inc": {"v": 1}})
        c.aggregate([{"$sort": {"_id": -1}}], batchSize=3)
        c.delete({"_id": 1})
        if explicit:
            c.end()
        c.find({}, sort={"_id": 1})
        yield c.finish()

    c = SessionClient("session_validation")
    c.start(causalConsistency=True, snapshot=True)
    c.start()
    c.invalid_write()
    c.find({})
    c.end()
    yield c.finish()
