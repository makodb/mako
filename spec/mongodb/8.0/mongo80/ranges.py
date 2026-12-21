"""Half-open integer zone and chunk intervals on the single config shard."""

from .placement import Placement
from .routing import CONFIG, SHARD, admin
from .terms import Bag, Contains, IfPresent, Number, OneOf, fail, ok, require


def point(value):
    require(type(value) is int and -(2**31) <= value < 2**31, "int32 shard key")
    return {"code": value}


def bounds(low, high):
    pair = [point(low), point(high)]
    require(low < high, "increasing interval")
    return pair


def zone_name(name):
    require(type(name) is str and name.isascii() and name.isalpha(), "simple zone name")


class Zones(Placement):
    """One fresh deployment. No other collection contributes zone ranges."""

    def __init__(self, label):
        super().__init__("zones_" + label)
        self.shard()
        self.members = set()
        self.ranges = {}

    def listing(self):
        tags = Bag(sorted(self.members)) if self.members else IfPresent([])
        row = Contains({"_id": SHARD, "host": CONFIG, "state": Number(1, True), "tags": tags})
        self.m.steps.append(admin("zone.membership", {"listShards": 1}, ok(shards=[row])))

    def add(self, name):
        zone_name(name)
        require(name not in self.members, "new zone association")
        self.members.add(name)
        self.m.steps.append(admin("zone.add", {"addShardToZone": SHARD, "zone": name}, ok()))
        self.listing()

    def remove(self, name):
        zone_name(name)
        require(name in self.members, "known zone association")
        used = name in self.ranges.values()
        if not used:
            self.members.remove(name)
        command = {"removeShardFromZone": SHARD, "zone": name}
        self.m.steps.append(admin("zone.referenced" if used else "zone.remove", command, fail() if used else ok()))
        self.listing()

    def update(self, low, high, name):
        start, end = bounds(low, high)
        command = {"updateZoneKeyRange": self.ns, "min": start, "max": end, "zone": name}
        pair = (low, high)
        if name is None:
            existing = self.ranges.pop(pair, None)
            if existing is None:
                # Only absence of a removal is specified for an inexact pair.
                self.m.steps.append(admin("zone.unmatched", command, OneOf((ok(), fail()))))
            else:
                self.m.steps.append(admin("zone.unbind", command, ok()))
            return
        zone_name(name)
        require(pair not in self.ranges, "new interval, not a reassignment")
        if name not in self.members:
            self.m.steps.append(admin("zone.unknown", command, fail()))
        elif any(low < upper and lower < high for lower, upper in self.ranges):
            self.m.steps.append(admin("zone.overlap", command, fail()))
        else:
            self.ranges[pair] = name
            self.m.steps.append(admin("zone.bind", command, ok()))

    def lookup(self, value):
        point(value)
        return next((z for (low, high), z in self.ranges.items() if low <= value < high), None)


class Chunks(Placement):
    """A ranged key without zones has one initial chunk spanning the key space."""

    def __init__(self, label):
        super().__init__("chunks_" + label)
        self.m.steps.append(admin("chunk.quiesce", {"balancerStop": 1}, ok()))
        self.shard()
        self.cuts = set()

    def split(self, value):
        spec = {"split": self.ns, "middle": point(value)}
        require(value not in self.cuts, "interior point")
        self.m.steps.append(admin("chunk.middle", spec, ok()))
        self.cuts.add(value)

    def median(self, value):
        spec = {"split": self.ns, "find": point(value)}
        lo = max((cut for cut in self.cuts if cut <= value), default=None)
        hi = min((cut for cut in self.cuts if value < cut), default=None)
        codes = sorted(row["code"] for row in self.m.state.data.values()
                       if (lo is None or lo <= row["code"]) and (hi is None or row["code"] < hi))
        if not codes:
            self.m.steps.append(admin("chunk.empty", spec, fail()))
            return
        require(len(codes) >= 3 and len(codes) % 2 and len(set(codes)) == len(codes) and value in codes,
                "odd number of distinct equally sized records including the selected value")
        self.m.steps.append(admin("chunk.median", spec, ok()))
        self.cuts.add(codes[len(codes) // 2])

    def merge(self, low, high):
        command = {"mergeChunks": self.ns, "bounds": bounds(low, high)}
        if low not in self.cuts or high not in self.cuts:
            self.m.steps.append(admin("chunk.endpoint", command, fail()))
            return
        interior = {x for x in self.cuts if low < x < high}
        require(interior, "merge at least two complete chunks")
        self.m.steps.append(admin("chunk.merge", command, ok()))
        self.cuts.difference_update(interior)

    def clear_invalid(self, low, high, *, also_find=False):
        command = {"clearJumboFlag": self.ns, "bounds": bounds(low, high)}
        if also_find:
            command["find"] = point(low)
        else:
            require(low not in self.cuts or high not in self.cuts, "misaligned chunk bounds")
        self.m.steps.append(admin("chunk.clear_select" if also_find else "chunk.clear_bounds", command, fail()))

    def merge_all(self, maximum=None):
        require(not self.cuts, "single initial chunk without eligible neighbors")
        spec = {"mergeAllChunksOnShard": self.ns, "shard": SHARD}
        if maximum is not None:
            require(type(maximum) is int and maximum >= 2, "positive merge budget")
            spec["maxNumberOfChunksToMerge"] = maximum
        self.m.steps.append(admin("chunk.all", spec, ok()))
