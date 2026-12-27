"""Manual migrations, delayed deletion and owner-visible data on a private pair."""

from dataclasses import replace

from . import dedicated_auto as auto, interval_moves, owners, partition_distribution as stats
from . import partition_moves, partitions, placement, replica, routing
from .terms import Bind, History, Kind, Ref, WallDelay, WithinDelay, ok, require


SUITE = "partition-cleanup"
CHUNK = "manual.move"
SLICE = "manual.slice"
ROWS = "manual.rows"
WINDOW = "manual.window"
DEFAULT, DEFER, BLOCK = "default", "defer", "block"
EAST, LOCAL = owners.SHARD, routing.SHARD
MODES = (DEFAULT, DEFER, BLOCK, "slice", "mixed", "successive")


def clock(when):
    return routing.admin(WINDOW, {"hello": 1}, ok(localTime=when), member=True)


class Transfer:
    def __init__(self, mode, cleanup):
        t = partition_moves.Transfer("right", name="manual_" + mode + ("_cleanup" if cleanup else ""),
                                     distribute=False)
        self.m, self.ns, self.ranges = t.m, t.ns, t.map
        self.retained = []
        stats.equalize(self.m)
        self.m.steps.extend(auto.parameter(900, change=False))
        if cleanup:
            self.m.steps.extend(auto.parameter(auto.SECONDS, change=True))
        self.ms = (auto.SECONDS if cleanup else 900) * 1000
        self.start = Ref("beforeMigration", Kind.WALL_TIME)
        self.m.steps.append(clock(Bind(self.start.name, self.start.kind)))

    def chunk(self, k, wait, *, alias=False):
        require(wait in (DEFAULT, DEFER, BLOCK) and self.ranges.owner(k) == LOCAL, "one donor chunk")
        before = self.ranges.index(k)
        selector, _ = (self.ranges.move(EAST, bounds=(0, 20)) if k == 0 and wait != DEFAULT
                       else self.ranges.move(EAST, point=k))
        cmd = {"moveChunk": self.ns, **selector, "to": EAST}
        require(not alias or wait != DEFAULT, "explicit wait value")
        if wait != DEFAULT:
            cmd["waitForDelete" if alias else "_waitForDelete"] = wait == BLOCK
        self.m.steps.append(routing.admin("manual.chunk_alias" if alias else CHUNK, cmd, ok()))
        if wait != BLOCK:
            self.retained.extend(d.copy() for key, d in self.m.state.data.items() if self.ranges.index(key) == before)
        self.inspect()

    def interior(self, *, wait=None):
        require(wait is None or type(wait) is bool, "boolean waitForDelete")
        low, high = interval_moves.selection(self.ranges, 1, 11)
        cmd = interval_moves.command(self.ns, low, high)
        if wait is not None:
            cmd = replace(cmd, request={**cmd.request, "waitForDelete": wait})
        self.m.steps.append(replace(cmd, rules=(*cmd.rules, "manual.wait" if wait is not None else SLICE)))
        if not wait:
            self.retained.extend(d.copy() for key, d in self.m.state.data.items() if low <= key < high)
        self.inspect()

    def issue(self, cmd):
        self.m.issue(cmd)
        step = self.m.steps[-1]
        self.m.steps[-1] = replace(step, rules=(*step.rules, ROWS))

    def inspect(self):
        m = self.m
        partitions.catalog(m, self.ranges)
        for owner in (LOCAL, EAST):
            if owner in self.ranges.shards:
                m.steps.extend(partition_moves.physical(m, owner, False))
        stats.inspect(m, self.ranges, retained=tuple(self.retained), equal_sizes=True, manual=True)
        rows = [d for k, d in sorted(m.state.data.items()) if self.ranges.owner(k) == EAST]
        cmd = {"find": m.collection, "sort": {"_id": 1}}
        m.steps.append(owners.DataStep((*routing.WIRE, ROWS), {**cmd, "$db": m.database},
                                       placement.cursor(rows, self.ns)))
        self.issue(cmd)
        if self.retained:
            m.steps.append(clock(WithinDelay(self.start, self.ms)))
        else:
            partitions.resident(m, self.ranges)

    def write(self):
        require(self.ranges.owner(4) == self.ranges.owner(7) == EAST, "update and insert on the new owner")
        self.issue({"update": self.m.collection, "updates": [{"q": {"_id": 4}, "u": {"$inc": {"rank": 9}}}]})
        self.issue({"insert": self.m.collection, "documents": [stats.new_row(7, True)]})
        self.inspect()

    def cleanup(self):
        require(self.retained and self.ms == auto.SECONDS * 1000, "a pending short delay")
        for step in auto.cleanup(self.ns):
            self.m.steps.append(clock(WallDelay(self.start, self.ms)) if auto.CLOCK in step.rules else step)
        self.retained.clear()
        self.inspect()


def program(mode, *, cleanup=False):
    require(mode in MODES and type(cleanup) is bool and (not cleanup or mode in (DEFAULT, "slice")),
            "one manual move or a bounded sequence")
    t = Transfer(mode, cleanup)
    if mode == "slice":
        t.interior()
    else:
        t.chunk(0, mode if mode in (DEFER, BLOCK) else DEFAULT)
    t.write()
    if mode in ("mixed", "successive"):
        t.chunk(-7, BLOCK if mode == "mixed" else DEFER)
        t.chunk(20, DEFER)
    if cleanup:
        t.cleanup()
    return History(t.m.name, t.m.finish().steps, replica.SHARDS)


def timed():
    return [program(mode, cleanup=True) for mode in (DEFAULT, "slice")]


def histories():
    return [*(program(mode) for mode in MODES), *timed()]
