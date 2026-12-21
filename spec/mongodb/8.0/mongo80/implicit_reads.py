"""Retryable finds on a private peer with a session-capable greeting."""

from dataclasses import dataclass

from . import client_batches, monitored_concern, query
from .client import Call, ClientHistory
from .terms import Bind, Contains, Kind, Long, Ref, Timestamp, require


IMPLICIT = "sessions/unified/implicit-sessions-default-causal-consistency"
RETRIES = "retryable_reads/unified/"
API = "mongoc_collection_find_with_opts"
DEFAULT = "default"


@dataclass(frozen=True)
class Case:
    suite: str
    index: int
    code: int
    collection: str
    level: str | None = None

    @property
    def database(self):
        return "implicit-cc-tests" if self.suite == IMPLICIT else "retryable-reads-tests"

    @property
    def name(self):
        return "implicit_retry_" + (self.level or DEFAULT if self.suite == IMPLICIT else str(self.code))

    @property
    def rules(self):
        return ("client.implicit_retry", "client.implicit_shutdown") if self.code == 11600 else ("client.implicit_retry",)

    def hello(self):
        return monitored_concern.Case().hello()

    def reconnect(self):
        if self.code == 11600:
            return {"after": 1, "handshake": client_batches.GREETING,
                    "limits": {**self.hello(), "connectionId": Long(848)}}
        return None

    def source(self):
        if self.suite == IMPLICIT:
            require(self.code == 11600 and self.level in (None, "snapshot", "linearizable"),
                    "implicit read concern fixture")
            return [{"_id": 1, "x": self.level or DEFAULT}], {}
        require(self.code in (134, 262) and self.level is None, "retryable cursor codes")
        return [{"_id": i, "x": 11 * i} for i in (1, 2, 3)], {"_id": {"$gt": 1}}

    def compile(self):
        docs, selector = self.source()
        match = query.predicate(selector, set())
        rows = [row for row in docs if match(row)]
        request = {"api": API, "database": self.database, "collection": self.collection, "filter": selector}
        body = {"find": self.collection, "filter": selector}
        absent = ("txnNumber", "autocommit", "startTransaction")
        if self.level:
            request["collectionReadConcern"] = {"level": self.level}
            body["readConcern"] = {"level": self.level}
        else:
            absent += ("readConcern",)

        def started(identifier):
            command = Contains({**body, "lsid": {"id": identifier}}, absent)
            return {"name": "find", "database": self.database, "command": command}

        session = Ref("logical", Kind.UUID4)
        first = started(Bind(session.name, session.kind))
        again = started(session)
        expected = Contains({"events": [first, again], "success": True, "rows": rows}, ("error", "errorReply"))
        call = Call(self.rules, "find", request, expected)
        plan = ClientHistory(self.name, (call,), profile="replica", retry_reads=True)
        # Giving the client a real operation time makes accidental causal
        # propagation observable on the second attempt.
        failure = {"ok": 0.0, "code": self.code, "errmsg": "scripted retryable read error",
                   "operationTime": Timestamp(23 << 32 | 7)}
        cursor = {"ns": self.database + "." + self.collection, "id": Long(0), "firstBatch": rows}
        success = {"ok": 1.0, "cursor": cursor}
        end = Contains({"endSessions": [{"id": session}]}, ("lsid", "txnNumber", "autocommit"))
        close = {"name": "endSessions", "database": "admin", "command": end}
        return plan, ((first, failure), (again, success), (close, {"ok": 1.0}))


CASES = (
    Case(IMPLICIT, 0, 11600, "coll-default"),
    Case(IMPLICIT, 1, 11600, "coll-snapshot", "snapshot"),
    Case(IMPLICIT, 2, 11600, "coll-linearizable", "linearizable"),
    Case(RETRIES + "exceededTimeLimit", 0, 262, "exceededtimelimit-test"),
    Case(RETRIES + "readConcernMajorityNotAvailableYet", 0, 134, "readconcernmajoritynotavailableyet_test"),
)
