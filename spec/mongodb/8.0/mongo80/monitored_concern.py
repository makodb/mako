"""Retryable write concern errors on a private session-capable peer."""

from dataclasses import dataclass, replace

from . import apm, client_batches, replica, stable, writes
from .client import Call, ClientHistory
from .terms import Bind, Contains, Kind, Long, Number, Ref, ok, require


API = "mongoc_collection_insert_one"
APIS = (API, apm.NEW, *apm.HOOKS, apm.INSTALL, apm.FREE)
DB = "command-monitoring-tests"
COLL = "test"


@dataclass(frozen=True)
class Case:
    name: str = "monitor_concern_retry"
    rules: tuple[str, ...] = ("client.apm_concern",)

    def hello(self):
        return {"ok": 1.0, "ismaster": True, "helloOk": True, "setName": replica.SET_NAME,
                "logicalSessionTimeoutMinutes": 30, "connectionId": Long(847),
                "minWireVersion": 0, "maxWireVersion": 25, "maxWriteBatchSize": 100000,
                "maxBsonObjectSize": 16777216, "maxMessageSizeBytes": 48000000}

    def reconnect(self):
        return {"after": 1, "handshake": client_batches.GREETING,
                "limits": {**self.hello(), "connectionId": Long(848)}}

    def compile(self):
        calls = [apm.registration(api) for api in (apm.NEW, *apm.HOOKS, apm.INSTALL, apm.FREE)]
        document = {"_id": 2, "x": 22}
        original = {"insert": COLL, "documents": [document], "ordered": True}
        state = {1: {"_id": 1, "x": 11}}
        accepted = writes.insert(state, original, set()).fields
        require("writeErrors" not in accepted, "nonconflicting write")
        count = accepted["n"]
        session = Ref("logical", Kind.UUID4)

        def started(identifier):
            cmd = {**original, "lsid": {"id": identifier}, "txnNumber": Long(1)}
            absent = ("startTransaction", "autocommit", *stable.API_KEYS)
            return {"name": "insert", "database": DB, "command": Contains(cmd, absent)}

        first = started(Bind(session.name, session.kind))
        repeat = started(session)
        success = {"ok": 1, "n": count.value}
        error = {"code": 91, "errmsg": "scripted acknowledgement issue"}
        concern = {**success, "writeConcernError": error, "errorLabels": ["RetryableWriteError"]}
        # A single transition is replayed for the identical logical write.
        ack = Contains({"ok": Number(1), "n": count, "writeConcernError": Contains(error),
                        "errorLabels": concern["errorLabels"]}, ("writeErrors",))
        callbacks = apm.pair(first, 0, ack, None, peer_connection=self.hello()["connectionId"])
        callbacks += apm.pair(repeat, 0, ok(n=count), None, 1,
                              peer_connection=self.reconnect()["limits"]["connectionId"])
        reply = Contains({"insertedCount": count.value, "insertedId": document["_id"]},
                         ("writeErrors", "writeConcernErrors", "writeConcernError"))
        req = {"api": API, "database": DB, "collection": COLL, "document": document, "observeApm": True}
        observation = {"callbacks": callbacks, "events": [repeat, repeat], "success": True, "reply": reply}
        calls.append(Call(self.rules, "insert", req, Contains(observation, ("error",))))
        calls.append(apm.registration(apm.INSTALL, clear=True))
        end = Contains({"endSessions": [{"id": session}]}, ("lsid", "txnNumber", "autocommit"))
        close = {"name": "endSessions", "database": "admin", "command": end}
        exchanges = ((first, concern), (repeat, success), (close, {"ok": 1.0}))
        steps = tuple(replace(c, rules=self.rules) for c in calls)
        return ClientHistory(self.name, steps, profile="replica", retry_writes=True), exchanges


CASES = (Case(),)
