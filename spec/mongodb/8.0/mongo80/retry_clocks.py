"""Rebuild a retried read and distinguish the clocks on the following read."""

from dataclasses import dataclass

from . import monitored_concern
from .client import Call, ClientHistory
from .terms import Binary, Bind, Contains, Kind, Long, Ref, Timestamp, require


FIND = "mongoc_collection_find_with_opts"
START = "mongoc_client_start_session"
END = "mongoc_client_session_destroy"
CLOSE = "mongoc_client_destroy"
APIS = (FIND, START, END, CLOSE)
BASE = "client.retry_clock_control"
FRESH = "client.retry_clock_refresh"
RETAIN = "client.retry_clock_261"
FORMS = ("implicit", "causal", "optout")
CHANGES = ("older", "cluster", "operation", "both")


def time(i):
    return Timestamp(23 << 32 | i)


def cluster(i):
    return {"clusterTime": time(i), "signature": {"hash": Binary(bytes(20)), "keyId": Long(0)}}


@dataclass(frozen=True)
class Case:
    mode: str
    change: str
    level: bool
    release: bool = False

    def __post_init__(self):
        require(self.mode in FORMS and self.change in CHANGES and type(self.level) is bool
                and type(self.release) is bool and (not self.release or self.changes_retry),
                "distinct retry clock controls")

    @property
    def changes_retry(self):
        return self.change in ("cluster", "both") or (self.change == "operation" and self.mode == "causal")

    @property
    def name(self):
        base = f"peer_retry_clock_{self.mode}_{self.change}_" + ("level" if self.level else "default")
        return base + ("_261" if self.release else "")

    @property
    def rules(self):
        if not self.changes_retry:
            return (BASE,)
        return (RETAIN if self.release else FRESH,)

    def hello(self):
        return {**monitored_concern.Case().hello(), "$clusterTime": cluster(10)}

    def compile(self):
        calls = []
        replies = []
        collection = "clock_reads"
        explicit = self.mode != "implicit"
        causal = self.mode == "causal"
        advance = self.change in ("operation", "both")
        after = 12 if self.change in ("cluster", "both") else 10
        logical = Ref("logical", Kind.UUID4)

        def add(api, args, events, **result):
            expected = Contains({"events": events, "success": True, **result}, ("error",))
            calls.append(Call(self.rules, events[0]["name"] if events else None,
                              {"api": api, **args}, expected))

        if explicit:
            add(START, {"causalConsistency": causal}, [])

        def started(key, clock, operation=None, first=False):
            sid = Bind(logical.name, logical.kind) if first else logical
            body = {"find": collection, "filter": {"_id": key}, "lsid": {"id": sid}, "$clusterTime": cluster(clock)}
            concern = {"level": "majority"} if self.level else {}
            if causal and operation is not None:
                concern["afterClusterTime"] = time(operation)
            absent = ("txnNumber", "autocommit", "startTransaction")
            if concern:
                body["readConcern"] = concern
            else:
                absent += ("readConcern",)
            return {"name": "find", "database": "contract", "command": Contains(body, absent)}

        error = {"ok": 0.0, "code": 134, "errmsg": "read concern not yet available"}
        if self.change != "operation":
            error["$clusterTime"] = cluster(12 if after == 12 else 8)
        if advance:
            error["operationTime"] = time(11)
        replies.append(error)
        retry = started(1, 10) if self.release else started(1, after, 11 if advance else None)
        for key in (1, 2):
            args = {"collection": collection, "filter": {"_id": key}}
            if explicit:
                args["useSession"] = True
            if self.level:
                args["collectionReadConcern"] = "majority"
            events = ([started(1, 10, first=True), retry] if key == 1 else
                      [started(2, after, 11 if advance else 9)])
            rows = [{"_id": key}]
            add(FIND, args, events, rows=rows)
            # The successful reply is older than the time on the error. A
            # later operation reveals whether the driver retained that error time.
            replies.append({"ok": 1.0, "$clusterTime": cluster(9), "operationTime": time(9),
                            "cursor": {"id": Long(0), "ns": "contract." + collection, "firstBatch": rows}})

        if explicit:
            add(END, {}, [])
        body = Contains({"endSessions": [{"id": logical}]}, ("lsid", "txnNumber"))
        add(CLOSE, {}, [{"name": "endSessions", "database": "admin", "command": body}])
        replies.append({"ok": 1.0})
        plan = ClientHistory(self.name, tuple(calls), profile="replica", retry_reads=True)
        return plan, tuple(replies)


PUBLIC = tuple(Case(mode, change, level) for mode in FORMS for change in CHANGES for level in (False, True))
CASES = (*PUBLIC, *(Case(c.mode, c.change, c.level, True) for c in PUBLIC if c.changes_retry))
