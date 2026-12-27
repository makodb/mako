"""Tailable cursors on a nonempty serial insert stream with no rollover."""

from copy import deepcopy

from .capped import Collection, WIRE
from .predicate import predicate
from .terms import Bind, Contains, Kind, Ref, Step, fail, ok, require


class Tail:
    def __init__(self, name):
        self.store = Collection("tail_" + name)
        self.cursor = None
        self.position = 0
        self.scanned = []
        self.wait = False
        self.match = None

    def batch(self, size):
        require(type(size) is int and 0 < size <= 8, "bounded batch")
        rows = []
        records = list(self.store.data.values())
        require(records[:self.position] == self.scanned, "no overwrite at or before the cursor")
        while self.position < len(records) and len(rows) < size:
            row = records[self.position]
            self.scanned.append(deepcopy(row))
            self.position += 1
            if self.match(row):
                rows.append(deepcopy(row))
        return rows

    def response(self, opening, size):
        handle = Bind(self.cursor.name, Kind.LIVE_CURSOR) if opening else self.cursor
        name = "firstBatch" if opening else "nextBatch"
        batch = self.batch(size)
        return ok(cursor=Contains({"ns": self.store.m.database + "." + self.store.name,
                                    "id": handle, name: batch}))

    def open(self, selector, wait):
        c = self.store
        require(not self.cursor and not self.position and c.data and type(wait) is bool,
                "one nonempty source")
        request = {"find": c.name, "filter": selector, "tailable": True, "awaitData": wait,
                   "batchSize": 2, "comment": {"type": "follow"}, "noCursorTimeout": True}
        if not c.size:
            c.emit(request, fail(), "tail.ordinary")
            return
        require(c.maximum is None and len(c.data) < 20, "no overwrite")
        self.match = predicate(selector, set())
        require(any(self.match(row) for row in c.data.values()), "initial match")
        self.cursor = Ref("tail")
        self.wait = wait
        c.emit(request, self.response(True, 2), "tail.open", "cursor.reply")

    def more(self, size=2, timeout=None, note=None):
        require(self.cursor, "open cursor")
        request = {"getMore": self.cursor, "collection": self.store.name, "batchSize": size}
        rules = ["tail.follow", "cursor.reply", "cursor.more"]
        if timeout is not None:
            require(self.wait and type(timeout) is int and 0 < timeout <= 1000, "awaitData wait")
            request["maxTimeMS"] = timeout
            rules.append("tail.await")
        if note is not None:
            request["comment"] = note
            rules.append("tail.comment")
        self.store.emit(request, self.response(False, size), *rules)

    def close(self):
        require(self.cursor, "open cursor")
        c, handle = self.store, self.cursor
        c.emit({"killCursors": c.name, "cursors": [handle]},
               ok(cursorsKilled=[handle], cursorsNotFound=[], cursorsAlive=[], cursorsUnknown=[]),
               "cursor.kill")
        c.emit({"getMore": handle, "collection": c.name}, fail(43), "cursor.closed")
        self.cursor = None

    def finish(self):
        require(self.cursor is None, "leaked tailable cursor")
        return self.store.m.finish()


def histories():
    ordinary = Tail("ordinary")
    ordinary.store.insert(7)
    ordinary.open({}, False)
    yield ordinary.finish()
    for wait in (False, True):
        tail = Tail("await" if wait else "poll")
        c = tail.store
        c.create()
        for key in (5, 2, 8, 6):
            c.insert(key)
        tail.open({"v": {"$gte": 30}}, wait)
        tail.more(timeout=50 if wait else None)
        tail.more(timeout=15 if wait else None, note={"phase": "idle"})
        c.insert(1)
        tail.more(timeout=25 if wait else None)
        for key in (3, 9, 4):
            c.insert(key)
        tail.more(size=1, timeout=40 if wait else None)
        tail.more(timeout=40 if wait else None, note="new records")
        tail.more(timeout=20 if wait else None)
        tail.close()
        yield tail.finish()
