"""A libmongoc cursor that survives empty batches and observes later inserts."""

from copy import deepcopy

from .client import Call, Client, event
from .terms import Bind, Contains, Kind, Long, Ref, require


class Cursor(Client):
    def __init__(self, name):
        super().__init__("tail_" + name)
        self.live = False
        self.primed = False
        self.cursor = Ref("cursor")
        self.wait = False
        self.timeout = 0
        self.position = 0
        self.current = None
        self.comment = {"use": "tail"}

    def record(self, api, rule, result, *, args=None, started=None, absent=()):
        request = {"api": "mongoc_" + api, **(args or {})}
        fields = {"events": [started] if started else [], **result}
        rules = (rule, "client.monitor") if started else (rule,)
        self.calls.append(Call(rules, started["name"] if started else None, request,
                               Contains(fields, ("error", *absent))))

    def create(self):
        opts = {"capped": True, "size": 65536}
        self.record("database_create_collection", "client.capped", {"success": True},
                    args={"collection": self.collection, "opts": opts},
                    started=event({"create": self.collection, **opts}))

    def open(self, wait, timeout=0):
        require(not self.live and not self.primed and self.data, "one cursor with a populated source")
        require(type(wait) is bool and type(timeout) is int and 0 <= timeout <= 1000, "bounded wait")
        self.live, self.wait, self.timeout = True, wait, timeout
        opts = {"tailable": True, "awaitData": wait, "comment": self.comment}
        if timeout:
            opts["maxAwaitTimeMS"] = Long(timeout)
        self.record("collection_find_with_opts", "client.cursor_open", {"success": True},
                    args={"collection": self.collection, "opts": opts, "filter": {}, "keepCursor": True})

    def set_timeout(self, milliseconds):
        require(self.live and type(milliseconds) is int and 0 < milliseconds <= 1000, "timeout")
        if not self.primed:
            self.timeout = milliseconds
        self.record("cursor_set_max_await_time_ms", "client.cursor_wait", {}, args={"milliseconds": milliseconds})
        self.get_timeout()

    def get_timeout(self):
        require(self.live, "live cursor")
        self.record("cursor_get_max_await_time_ms", "client.cursor_wait", {"milliseconds": Long(self.timeout)})

    def inspect(self, *, bind=False):
        require(self.live and (not bind or self.primed), "live or unprimed cursor")
        handle = self.cursor if self.primed else Long(0)
        if bind:
            handle = Bind(self.cursor.name, Kind.LIVE_CURSOR)
        self.record("cursor_get_id", "client.cursor_id", {"id": handle})
        self.record("cursor_more", "client.cursor_more", {"more": True})
        self.record("cursor_error", "client.cursor_error", {"failed": False}, absent=("message",))
        if self.primed:
            self.record("cursor_current", "client.cursor_current", {"row": self.current})

    def advance(self):
        require(self.live, "open a cursor before iteration")
        rows = list(self.data.values())
        require(len(rows) - self.position in (0, 1), "one new document per refresh")
        initial = not self.primed
        if initial:
            request = {"find": self.collection, "filter": {}, "tailable": True, "awaitData": self.wait,
                       "comment": self.comment}
            started = event(request, ("maxAwaitTimeMS", "maxTimeMS"))
            self.primed = True
        else:
            request = {"getMore": self.cursor, "collection": self.collection, "comment": self.comment}
            absent = ("maxAwaitTimeMS", "tailable", "awaitData")
            if self.wait and self.timeout:
                request["maxTimeMS"] = Long(self.timeout)
            else:
                absent += ("maxTimeMS",)
            started = event(request, absent)
        found = self.position < len(rows)
        self.current = deepcopy(rows[self.position]) if found else None
        self.position += int(found)
        fields = {"advanced": found}
        if found:
            fields["row"] = self.current
        self.record("cursor_next", "client.cursor_next", fields, started=started,
                    absent=() if found else ("row",))
        self.inspect(bind=initial)

    def close(self):
        require(self.live and self.primed, "destroy an allocated server cursor")
        self.record("cursor_destroy", "client.cursor_destroy", {},
                    started=event({"killCursors": self.collection, "cursors": [self.cursor]}))
        self.live = False

    def finish(self):
        require(not self.live, "leaked C cursor")
        return super().finish()


def histories():
    for name, wait, timeout in (("setter", True, 0), ("option", True, 25), ("poll", False, 25)):
        c = Cursor(name)
        c.create()
        c.insert([{"_id": 7, "tag": "first"}])
        c.open(wait, timeout)
        c.inspect()
        c.get_timeout()
        if not timeout:
            c.set_timeout(20)
        c.advance()
        c.set_timeout(60)
        c.advance()
        c.insert([{"_id": 1, "tag": "later"}])
        c.advance()
        c.close()
        yield c.finish()
