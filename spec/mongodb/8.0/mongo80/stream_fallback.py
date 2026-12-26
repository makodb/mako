"""Ordinary live cursors and automatic watch resumption on a private C driver peer."""

from dataclasses import dataclass

from . import monitored_concern
from .client import Call, ClientHistory
from .terms import Bind, Contains, Kind, Long, Ref, Timestamp, require


SUITE = "stream-fallback"
COLL = "event_positions"
ID = Long(473)
FIRST = Timestamp(12 << 32 | 8)
EXPLICIT = Timestamp(11 << 32 | 7)
TOKEN = {"_data": "position"}
FAILURE = {"ok": 0.0, "code": 43, "errmsg": "cursor no longer exists", "errorLabels": ["ResumableChangeStreamError"]}
CLOSED = {"ok": 1.0, "cursorsKilled": [ID], "cursorsNotFound": [], "cursorsAlive": [], "cursorsUnknown": []}
APIS = tuple("mongoc_" + x for x in (
    "collection_find_with_opts", "collection_aggregate", "cursor_next", "cursor_get_id", "cursor_more",
    "cursor_error_document", "cursor_destroy", "collection_watch", "change_stream_next",
    "change_stream_get_resume_token", "change_stream_error_document", "change_stream_destroy", "client_destroy"))
RESUME = {"saved": "client.stream_save_time", "missing": "client.stream_no_time",
          "explicit": "client.stream_original_time", "batch": "client.stream_prefer_batch"}
ORDINARY = {"find": "client.stream_find_control", "aggregate": "client.stream_aggregate_cursor"}
NAMESPACE = {"ns_drain": "client.cursor_namespace_next", "ns_close": "client.cursor_namespace_close"}
NO_TOKEN = {"first_no_id": "client.stream_first_no_id", "next_no_id": "client.stream_next_no_id"}
KILL_FAILURE = {"ok": 0.0, "code": 43, "errmsg": "cursor already gone"}


def batch(initial, cursor_id, rows, *, stamp=None, token=None):
    key = "firstBatch" if initial else "nextBatch"
    cursor = {"id": cursor_id, "ns": "contract." + COLL, key: rows}
    if token:
        cursor["postBatchResumeToken"] = token
    return {"ok": 1.0, "cursor": cursor, **({"operationTime": stamp} if stamp else {})}


@dataclass(frozen=True)
class Case:
    api: str
    shape: str
    filtered: bool = False

    def __post_init__(self):
        require(type(self.filtered) is bool and (
            self.api == "watch" and self.shape in (*RESUME, *NO_TOKEN, "kill_error") or
            self.api in ORDINARY and self.shape in ("drain", "fault", *NAMESPACE)), "stream response case")

    @property
    def name(self):
        return f"peer_stream_{self.api}_{self.shape}_" + ("filter" if self.filtered else "plain")

    @property
    def rules(self):
        if self.shape in NAMESPACE:
            return (NAMESPACE[self.shape],)
        if self.shape in NO_TOKEN:
            return (NO_TOKEN[self.shape],)
        if self.shape == "kill_error":
            return ("client.stream_kill_error",)
        return (RESUME[self.shape] if self.api == "watch" else ORDINARY[self.api],)

    def hello(self):
        return monitored_concern.Case().hello()

    def compile(self):
        calls, replies = [], []
        session = Ref("monitorSession", Kind.UUID4)
        query = {"operationType": "insert"} if self.filtered else {}
        tail = [{"$match": query}] if query else []

        def sent(body, reply, absent=()):
            first = not replies
            replies.append(reply)
            command = {**body, "lsid": {"id": Bind(session.name, session.kind) if first else session}}
            return {"name": next(iter(body)), "database": "contract", "command": Contains(command, absent)}

        def call(api, args=None, events=(), absent=(), **values):
            result = Contains({"events": list(events), **values}, ("error", *absent))
            calls.append(Call(self.rules, events[0]["name"] if events else None,
                              {"api": "mongoc_" + api, **(args or {})}, result))

        def aggregate(stage, reply):
            fields = {"aggregate": COLL, "pipeline": [{"$changeStream": stage}, *tail], "cursor": {}}
            return sent(fields, reply, ("resumeAfter", "startAfter", "startAtOperationTime"))

        def more(reply):
            return sent({"getMore": ID, "collection": COLL}, reply)

        def kill():
            return sent({"killCursors": COLL, "cursors": [ID]}, KILL_FAILURE if self.shape == "kill_error" else CLOSED)

        if self.shape in NAMESPACE:
            self.namespace(call, sent, query, tail)
        elif self.shape in NO_TOKEN:
            # A successful server reply is essential here. A command
            # error cannot witness the driver's local missing-token rule.
            row = {"operationType": "insert"}
            first = self.shape == "first_no_id"
            acquire = aggregate({}, batch(True, ID, [row] if first else []))
            call("collection_watch", {"collection": COLL, "opts": {}, "pipeline": tail}, [acquire], success=True)
            events = [] if first else [more(batch(False, ID, [row]))]
            call("change_stream_next", events=events, success=False, absent=("event",))
            for _ in range(2):
                call("change_stream_error_document", success=True, hasError=True, domain="other", code=51,
                     message="Cannot provide resume functionality when the resume token is missing", reply={})
                call("change_stream_next", success=False, absent=("event",))
            call("change_stream_get_resume_token", success=True, token=None)
            call("change_stream_destroy", events=[kill()], success=True)
        elif self.api == "watch":
            stage = {"startAtOperationTime": EXPLICIT} if self.shape == "explicit" else {}
            token = TOKEN if self.shape == "batch" else None
            stamp = FIRST if self.shape != "missing" else None
            acquire = aggregate(stage, batch(True, ID, [], stamp=stamp, token=token))
            call("collection_watch", {"collection": COLL, "opts": stage, "pipeline": tail}, [acquire], success=True)
            call("change_stream_get_resume_token", success=True, token=token)
            position = {"saved": {"startAtOperationTime": FIRST}, "kill_error": {"startAtOperationTime": FIRST},
                        "missing": {}, "explicit": stage,
                        "batch": {"resumeAfter": TOKEN}}[self.shape]
            change = {"_id": {"_data": "later"}, "operationType": "insert"}
            events = [more(FAILURE), kill(), aggregate(position, batch(True, Long(0), [change]))]
            call("change_stream_next", events=events, success=True, event=change)
            call("change_stream_get_resume_token", success=True, token=change["_id"])
            call("change_stream_error_document", success=True, hasError=False, absent=("message", "reply"))
            call("change_stream_destroy", success=True)
        else:
            opening = batch(True, ID, [])
            args = {"collection": COLL, "keepCursor": True}
            if self.api == "find":
                opts = {"tailable": True, "awaitData": True}
                call("collection_find_with_opts", {**args, "filter": query, "opts": opts}, success=True)
                initial = sent({"find": COLL, "filter": query, **opts}, opening)
            else:
                args.update(opts={}, pipeline=[{"$changeStream": {}}, *tail])
                call("collection_aggregate", args, success=True)
                initial = aggregate({}, opening)
            call("cursor_get_id", id=Long(0))
            call("cursor_next", events=[initial, more(batch(False, ID, []))], advanced=False, absent=("row",))
            call("cursor_more", more=True)
            call("cursor_get_id", id=ID)
            call("cursor_error_document", failed=False, absent=("message", "reply"))
            if self.shape == "fault":
                call("cursor_next", events=[more(FAILURE)], advanced=False, absent=("row",))
                call("cursor_error_document", failed=True, message=Kind.NONEMPTY, reply=FAILURE)
                call("cursor_destroy", events=[kill()])
            else:
                # Even an ordinary row without a token must be returned.
                row = {"operationType": "insert"}
                call("cursor_next", events=[more(batch(False, Long(0), [row]))], advanced=True, row=row)
                call("cursor_get_id", id=Long(0))
                call("cursor_destroy")
        end = {"name": "endSessions", "database": "admin",
               "command": Contains({"endSessions": [{"id": session}]}, ("lsid",))}
        call("client_destroy", events=[end], success=True)
        replies.append({"ok": 1.0})
        return ClientHistory(self.name, tuple(calls), profile="replica"), tuple(replies)


    def namespace(self, call, sent, query, tail):
        # A private peer can exercise a namespace change without a
        # concurrent DDL operation invalidating a real server cursor.
        before, after = "first.collection", "second.collection"
        updated = Long(2**33 + 5)
        one, two, three, four = ({"_id": i, "operationType": "insert"} for i in range(1, 5))

        def reply(first, coll, cursor_id, rows):
            result = batch(first, cursor_id, rows)
            result["cursor"]["ns"] = "contract." + coll
            return result

        args = {"collection": COLL, "keepCursor": True, "opts": {}}
        if self.api == "find":
            call("collection_find_with_opts", {**args, "filter": query}, success=True)
            command = {"find": COLL, "filter": query}
        else:
            call("collection_aggregate", {**args, "pipeline": tail}, success=True)
            command = {"aggregate": COLL, "pipeline": tail, "cursor": {}}
        first = sent(command, reply(True, before, ID, [one]))
        call("cursor_next", events=[first], advanced=True, row=one)
        call("cursor_get_id", id=ID)
        turn = sent({"getMore": ID, "collection": before}, reply(False, after, updated, [two, three]))
        call("cursor_next", events=[turn], advanced=True, row=two)
        call("cursor_get_id", id=updated)
        if self.shape == "ns_close":
            # Destroy with one row still buffered.
            cleanup = sent({"killCursors": after, "cursors": [updated]}, {**CLOSED, "cursorsKilled": [updated]})
            call("cursor_destroy", events=[cleanup])
        else:
            call("cursor_next", advanced=True, row=three)
            turn = sent({"getMore": updated, "collection": after}, reply(False, after, Long(0), [four]))
            call("cursor_next", events=[turn], advanced=True, row=four)
            call("cursor_get_id", id=Long(0))
            call("cursor_destroy")


CASES = tuple(Case(api, shape, filtered) for filtered in (False, True)
              for api in ("find", "aggregate", "watch")
              for shape in ((*RESUME, *NO_TOKEN, "kill_error") if api == "watch" else ("drain", "fault", *NAMESPACE)))
