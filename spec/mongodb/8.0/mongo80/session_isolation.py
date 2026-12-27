"""Limit a manually advanced cluster time to its explicit session."""

from dataclasses import dataclass

from .client import Call, ClientHistory
from .retry_clocks import CLOSE, END, FIND, START, cluster
from . import monitored_concern
from .terms import Bag, Binary, Bind, Contains, Kind, Long, Ref, require


SUITE = "session-isolation"
ADVANCE = "mongoc_client_session_advance_cluster_time"
GET = "mongoc_client_session_get_cluster_time"
APIS = (START, ADVANCE, GET, FIND, END, CLOSE)
OWN = "client.session_time_owner"
SHARED = "client.session_time_received"
COLL = "isolated_clocks"


def proposed(increment, label):
    # Equal timestamps with different opaque signatures are not interchangeable.
    document = cluster(increment)
    document["signature"]["hash"] = Binary(bytes([label]) * 20)
    return document


@dataclass(frozen=True)
class Case:
    newer: str
    causal: bool

    def __post_init__(self):
        require(self.newer in ("neither", "explicit", "implicit") and type(self.causal) is bool,
                "bounded session clock change")

    @property
    def name(self):
        return "peer_session_isolation_" + self.newer + ("_causal" if self.causal else "_optout")

    @property
    def rules(self):
        return (OWN, SHARED)

    def hello(self):
        return {**monitored_concern.Case().hello(), "$clusterTime": cluster(10)}

    def compile(self):
        calls, replies = [], []

        def add(api, args, events, rule, **output):
            expect = Contains({"events": events, "success": True, **output}, ("error",))
            command = events[0]["name"] if events else None
            calls.append(Call((rule,), command, {"api": api, **args}, expect))

        def read(key, explicit, clock, reply):
            sid = "owned" if explicit else "other"
            identity = Bind(sid, Kind.UUID4, fresh=True) if key < 3 else Ref(sid, Kind.UUID4)
            args = {"collection": COLL, "filter": {"_id": key}}
            if explicit:
                args["useSession"] = True
            body = Contains({"find": COLL, "filter": args["filter"], "lsid": {"id": identity},
                             "$clusterTime": clock}, ("readConcern", "txnNumber", "startTransaction", "autocommit"))
            event = {"name": "find", "database": "contract", "command": body}
            rows = [{"_id": key}]
            add(FIND, args, [event], OWN if key < 3 else SHARED, rows=rows)
            replies.append({"ok": 1.0, "$clusterTime": cluster(reply),
                            "cursor": {"id": Long(0), "ns": "contract." + COLL, "firstBatch": rows}})

        add(START, {"causalConsistency": self.causal}, [], OWN)
        add(GET, {}, [], OWN, cluster=None)
        manual = proposed(19, 1)
        for proposal in (manual, proposed(19, 2), proposed(17, 3)):
            add(ADVANCE, {"cluster": proposal}, [], OWN)
            add(GET, {}, [], OWN, cluster=manual)

        # First use another session while the manual time is still local.
        read(1, False, cluster(10), 11)
        add(GET, {}, [], OWN, cluster=manual)
        first = 25 if self.newer == "explicit" else 12
        read(2, True, manual, first)
        saved = cluster(first) if first > 19 else manual
        add(GET, {}, [], SHARED, cluster=saved)

        # The client received first. It did not receive the proposed document.
        second = 30 if self.newer == "implicit" else 13
        read(3, False, cluster(first), second)
        add(GET, {}, [], SHARED, cluster=saved)
        read(4, True, cluster(second) if second == 30 else saved, 9)
        add(GET, {}, [], SHARED, cluster=saved)
        add(END, {}, [], SHARED)

        identities = Bag([{"id": Ref(sid, Kind.UUID4)} for sid in ("owned", "other")])
        close = Contains({"endSessions": identities, "$clusterTime": cluster(max(first, second))},
                         ("lsid", "txnNumber"))
        add(CLOSE, {}, [{"name": "endSessions", "database": "admin", "command": close}], SHARED)
        replies.append({"ok": 1.0})
        return ClientHistory(self.name, tuple(calls), profile="replica"), tuple(replies)


CASES = tuple(Case(change, causal) for change in ("neither", "explicit", "implicit")
              for causal in (False, True))
