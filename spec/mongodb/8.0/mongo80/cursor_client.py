"""Explicit libmongoc cursor calls, including local operations and buffered state."""

from . import descriptions, query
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
        self.filter = {}

    def selected(self):
        return query.select(self.data.values(), {"filter": self.filter, "sort": self.order}, set())

    def open(self):
        require(not self.live and not self.primed and self.data, "one ordinary cursor")
        self.live = True
        self.rows = self.selected()
        self.record("collection_find_with_opts", "client.window_open", {"success": True},
                    args={"collection": self.collection, "filter": self.filter, "opts": {"sort": self.order},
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
                command = {"find": self.collection, "sort": self.order, "filter": self.filter}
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


class PinnedWindow(Window):
    """Two find handles on one selected endpoint with independent iteration."""

    copy = pinned = False

    def record(self, api, rule, result, *, args=None, **kw):
        if self.copy:
            args = {"cursorCopy": True, **(args or {})}
        super().record(api, rule, result, args=args, **kw)

    def select(self):
        require(not self.live and not self.primed, "select once before allocation")
        self.record("client_select_server", "client.describe_select", {"success": True}, args={"write": False})
        identity = descriptions.IDENTITY
        self.record("server_description_id", "client.describe_lookup",
                    {"success": True, "value": Bind(identity.name, identity.kind)}, args={"from": "current"})
        self.record("server_description_destroy", "client.describe_copy", {"success": True}, args={"from": "current"})

    def owner(self, *, host=False):
        assigned = self.pinned or self.primed
        require(self.live and (not host or self.primed), "execute before requesting the peer")
        self.record("cursor_get_server_id", "client.window_owner",
                    {"server": descriptions.IDENTITY if assigned else Long(0)})
        if host:
            self.record("cursor_get_host", "client.window_owner", {"host": descriptions.ADDRESS})

    def pin(self, *, zero=False):
        require(self.live, "allocated cursor")
        accepted = not (zero or self.pinned or self.primed)
        self.record("cursor_set_server_id", "client.window_owner", {"accepted": accepted},
                    args={"server": "zero" if zero else "selected"})
        self.pinned |= accepted
        self.owner()

    def clone(self):
        require(self.live and not self.copy and self.primed and self.held, "clone one open original")
        other = PinnedWindow("copy")
        other.collection, other.data, other.calls = self.collection, self.data, self.calls
        other.filter, other.order = self.filter.copy(), self.order.copy()
        other.limit, other.size = self.limit, self.size
        other.rows = other.selected()
        other.live = other.copy = True
        other.cursor = Ref("copiedCursor")
        self.record("cursor_clone", "client.window_clone", {"success": True})
        return other


def affinity():
    for profile in descriptions.PROFILES:
        source = PinnedWindow("owner_" + profile)
        source.select()
        source.insert(seed(), many=True)
        source.filter = {"_id": {"$gte": 2}}
        source.open()
        source.batch(3)
        source.owner()
        source.pin(zero=True)
        source.pin()
        source.pin()
        source.advance()
        source.owner(host=True)
        other = source.clone()
        other.settings()
        other.inspect()
        other.owner()
        other.batch(7)
        source.settings()
        source.advance()
        other.advance()
        other.owner(host=True)
        other.pin()
        source.inspect()
        while not other.done:
            other.advance()
        other.close()
        while not source.done:
            source.advance()
        source.owner(host=True)
        source.close()
        yield descriptions.View(source.finish().name, tuple(source.calls), profile)


def replies():
    """No discovery. Only complete cursors and locally rejected replies."""
    rows = [{"_id": 7}, {"_id": 2, "value": Long(8)}]
    cases = [
        ("empty", {"id": Long(0), "ns": "db.c", "firstBatch": []}),
        ("rows", {"id": Long(0), "ns": "db.c", "firstBatch": rows}),
        ("absent", None),
        ("no_batch", {"id": Long(0), "ns": "db.c"}),
        ("no_server", {"id": Long(15), "ns": "db.c", "firstBatch": rows}),
        ("bad_namespace", {"id": Long(15), "ns": "db.", "firstBatch": rows}),
        ("wrong_type", {"id": Long(15), "ns": 1, "firstBatch": rows}),
    ]
    c = ExplicitCursor("cursor_replies")
    for label, doc in cases:
        valid = label in ("empty", "rows")
        rule = "client.window_reply" if valid else "client.window_invalid"
        args = {"reply": {"ok": 1, **({"cursor": doc} if doc else {})}}
        if label in ("bad_namespace", "wrong_type"):
            # A nonzero id distinguishes a malformed namespace from a missing server.
            args["opts"] = {"serverId": 1}
        if label == "rows":
            args["opts"] = {"batchSize": 4}
        c.record("cursor_new_from_command_reply_with_opts", rule, {"success": True}, args=args)
        c.record("cursor_get_id", rule, {"id": Long(0)})
        status = {"failed": False} if valid else {"failed": True, "invalidCursor": True, "message": Kind.NONEMPTY}
        absent = ("message", "invalidCursor") if valid else ()
        c.record("cursor_error", rule, status, absent=absent)
        if valid:
            for row in doc["firstBatch"]:
                c.record("cursor_next", rule, {"advanced": True, "row": row})
                c.record("cursor_current", rule, {"row": row})
        c.record("cursor_next", rule, {"advanced": False}, absent=("row",))
        c.record("cursor_error", rule, status, absent=absent)
        c.record("cursor_destroy", rule, {})
    return c.finish()
