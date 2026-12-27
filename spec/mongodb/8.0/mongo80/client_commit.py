"""Session-aware peer programs for the C convenient transaction API."""

from dataclasses import dataclass, replace

from .callback_client import API
from .client import Call, ClientHistory
from .terms import Bind, Contains, Kind, Number, ok, require
from .transaction_client import TransactionClient


PROGRAMS = (
    ("ok",), ("unknown", "ok"), ("unknown", "unknown", "ok"),
    ("transient", "ok"), ("transient", "unknown", "ok"),
    ("unknown", "transient", "ok"), ("denied",), ("expired",), ("unknown", "expired"),
    ("nested",), ("unknown", "nested"), ("transient", "nested"),
)
TRANSIENT = "TransientTransactionError"
UNCERTAIN = "UnknownTransactionCommitResult"


def commit_reply(outcome):
    if outcome == "ok":
        return {"ok": 1.0}
    if outcome == "unknown":
        return {"ok": 1.0, "writeConcernError": {"code": 64, "errmsg": "write concern timeout"}}
    if outcome == "transient":
        return {"ok": 0.0, "code": 251, "codeName": "NoSuchTransaction",
                "errmsg": "retry transaction", "errorLabels": [TRANSIENT]}
    if outcome == "expired":
        return {"ok": 0.0, "code": 50, "codeName": "MaxTimeMSExpired", "errmsg": "expired"}
    if outcome == "nested":
        return {"ok": 1.0, "writeConcernError": {"code": 50, "codeName": "MaxTimeMSExpired", "errmsg": "expired"}}
    require(outcome == "denied", "unknown error program")
    return {"ok": 0.0, "code": 13, "codeName": "Unauthorized", "errmsg": "denied"}


@dataclass(frozen=True)
class Case:
    commits: tuple[str, ...]

    def __post_init__(self):
        require(self.commits in PROGRAMS, "bounded commit program")

    @property
    def name(self):
        return "commit_" + "_".join(self.commits)

    @property
    def rules(self):
        result = ["client.commit_peer"]
        if "unknown" in self.commits:
            result.append("client.commit_repeat")
        if "transient" in self.commits:
            result.append("client.commit_restart")
        if self.commits[-1] != "ok":
            result.append("client.commit_terminal")
        if self.commits[-1] == "nested":
            result.append("client.commit_nested")
        return tuple(result)

    def hello(self):
        return {"ok": 1.0, "ismaster": True, "helloOk": True, "msg": "isdbgrid",
                "logicalSessionTimeoutMinutes": 30, "minWireVersion": 0, "maxWireVersion": 25,
                "maxWriteBatchSize": 100000, "maxBsonObjectSize": 16777216, "maxMessageSizeBytes": 48000000}

    def compile(self):
        c = TransactionClient("peer")
        start = len(c.calls)
        attempts, previous, replies = 0, None, []
        for outcome in self.commits:
            if previous != "unknown":
                attempts += 1
                c.begin(level="snapshot", max_commit=20000)
                c.insert([{"_id": attempts}])
                replies.append({"ok": 1.0, "n": 1})
            c.complete(True)
            previous = outcome
            replies.append(commit_reply(outcome))

        events = [event for call in c.calls[start:] for event in call.expect.fields["events"]]
        del c.calls[start:]
        request = {"api": API, "collection": c.collection, "actions": ["return"] * attempts,
                   "level": "snapshot", "w": 1, "maxCommitTimeMS": 20000}
        success = previous == "ok"
        result = {"events": events, "success": success, "attempts": attempts,
                  "sessionMatches": True, "reply": ok()}
        if previous == "nested":
            detail = replies[-1]["writeConcernError"]
            result["reply"] = Contains({"ok": Number(1), "writeConcernError": detail, "errorLabels": [UNCERTAIN]},
                                       ("code", "codeName", "errmsg", "writeErrors"))
            result["error"] = Contains({"code": detail["code"], "message": Kind.NONEMPTY})
        elif not success:
            final = replies[-1]
            fields = {"ok": Number(0), "code": final["code"], "codeName": final["codeName"],
                      "errmsg": final["errmsg"]}
            if previous == "expired":
                fields["errorLabels"] = [UNCERTAIN]
            result["reply"] = Contains(fields, () if previous == "expired" else ("errorLabels",))
            result["error"] = Contains({"code": final["code"], "message": Kind.NONEMPTY})
        c.calls.append(Call(self.rules, "insert", request, Contains(result, ("error",) if success else ())))

        # Bind once at the first wire request. A separate environment binds the
        # same symbolic name on get_lsid for the public observations.
        first, *rest = events
        pattern = first["command"]
        fields = {**pattern.fields, "lsid": {"id": Bind(c.active.name, Kind.UUID4)}}
        first = {**first, "command": replace(pattern, fields=fields)}
        exchanges = list(zip((first, *rest), replies, strict=True))
        close = Contains({"endSessions": [{"id": c.active}]}, ("lsid", "txnNumber", "autocommit"))
        exchanges.append(({"name": "endSessions", "database": "admin", "command": close}, {"ok": 1.0}))
        c.end()
        calls = tuple(replace(s, rules=self.rules) for s in c.calls)
        return ClientHistory(self.name, calls, profile="replica"), tuple(exchanges)


CASES = tuple(Case(p) for p in PROGRAMS)
