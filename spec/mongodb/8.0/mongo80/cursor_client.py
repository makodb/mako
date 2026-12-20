"""Explicit libmongoc cursor calls, including local operations and buffered state."""

from . import query
from .client import Call, Client, event
from .histories import seed
from .terms import Bind, Contains, Kind, Long, Ref, require


class ExplicitCursor(Client):
    def __init__(self, name):
        super().__init__(name)
        self.live = self.primed = False
        self.cursor = Ref("cursor")
        self.position = 0
        self.current = None

    def record(self, api, rule, result, *, args=None, started=None, absent=()):
        request = {"api": "mongoc_" + api, **(args or {})}
        fields = {"events": [started] if started else [], **result}
        rules = (rule, "client.monitor") if started else (rule,)
        self.calls.append(Call(rules, started["name"] if started else None, request,
                               Contains(fields, ("error", *absent))))

    def finish(self):
        require(not self.live, "leaked C cursor")
        return super().finish()


class Window(ExplicitCursor):
    def __init__(self, name):
        super().__init__("window_" + name)
        self.limit = self.size = self.end = 0
        self.held = self.done = False
        self.order = {"_id": 1}

    def open(self):
        require(not self.live and not self.primed and self.data, "one ordinary cursor")
        self.live = True
        self.rows = query.order(list(self.data.values()), self.order, set())
        self.record("collection_find_with_opts", "client.window_open", {"success": True},
                    args={"collection": self.collection, "filter": {}, "opts": {"sort": self.order},
                          "keepCursor": True})
        self.settings()
        self.inspect()

    def settings(self):
        require(self.live, "allocated cursor")
        self.record("cursor_get_limit", "client.window_limit", {"limit": Long(self.limit)})
        self.record("cursor_get_batch_size", "client.window_size", {"batchSize": Long(self.size)})

    def set_limit(self, value):
        require(self.live and type(value) is int and 0 < abs(value) < 100, "small signed limit")
        require(self.primed or self.limit >= 0, "no resetting singleBatch")
        if not self.primed:
            self.limit = value
        self.record("cursor_set_limit", "client.window_limit", {"accepted": not self.primed},
                    args={"limit": Long(value)})
        self.settings()

    def batch(self, size):
        require(self.live and type(size) is int and 0 < size < 100, "positive batch size")
        self.size = size
        self.record("cursor_set_batch_size", "client.window_size", {}, args={"batchSize": size})
        self.settings()

    def inspect(self, *, bind=False):
        handle = self.cursor if self.held else Long(0)
        if bind:
            handle = Bind(self.cursor.name, Kind.LIVE_CURSOR)
        self.record("cursor_get_id", "client.window_id", {"id": handle})
        self.record("cursor_more", "client.window_state", {"more": not self.done})
        self.record("cursor_error", "client.window_state", {"failed": False}, absent=("message",))
        if self.primed:
            self.record("cursor_current", "client.window_state", {"row": self.current})

    def advance(self):
        require(self.live and not self.done, "cursor can still advance")
        first = not self.primed
        total = min(abs(self.limit), len(self.rows)) if self.limit else len(self.rows)
        started = None
        rule = "client.window_local"
        if first or self.position == self.end and self.held:
            size = self.size or 101
            if first:
                command = {"find": self.collection, "sort": self.order, "filter": {}}
                if self.limit:
                    command["limit"] = Long(abs(self.limit))
                if self.limit < 0:
                    command["singleBatch"] = True
                if self.size:
                    command["batchSize"] = Long(self.size)
                started = event(command, tuple(k for k in ("limit", "batchSize", "singleBatch")
                                               if k not in command))
                rule = "client.window_find"
            else:
                require(self.size and self.limit >= 0, "explicit positive refresh")
                if self.limit:
                    size = min(size, self.limit - self.position)
                started = event({"getMore": self.cursor, "collection": self.collection, "batchSize": Long(size)},
                                ("limit", "singleBatch", "sort", "filter"))
                rule = "client.window_refresh"
            require(self.limit < 0 or self.position + size != total, "ambiguous final full batch")
            self.end = min(total, self.position + size)
            self.held = self.limit >= 0 and self.end < total
            self.primed = True
        self.done = self.position == self.end
        self.current = None if self.done else self.rows[self.position]
        fields = {"advanced": not self.done}
        if not self.done:
            self.position += 1
            fields["row"] = self.current
        self.record("cursor_next", rule, fields, started=started, absent=("row",) if self.done else ())
        self.inspect(bind=first and self.held)

    def close(self, *, repeat=False):
        require(self.live and self.done and not self.held, "exhaust before destruction")
        if repeat:
            self.record("cursor_next", "client.window_done", {"advanced": False}, absent=("row",))
            self.record("cursor_error", "client.window_done", {"failed": True, "message": Kind.NONEMPTY})
            self.record("cursor_more", "client.window_done", {"more": False})
        self.record("cursor_destroy", "client.window_destroy", {})
        self.live = False


def histories():
    for name, limit in (("resize", 6), ("single", -2), ("unlimited", 0)):
        c = Window(name)
        c.insert(seed(), many=True)
        c.open()
        if limit:
            c.set_limit(limit)
        if limit >= 0:
            c.batch(2)
        c.advance()
        c.set_limit(4)
        if limit == 6:
            c.batch(9)
        while not c.done:
            c.advance()
        c.close(repeat=limit == 0)
        yield c.finish()
