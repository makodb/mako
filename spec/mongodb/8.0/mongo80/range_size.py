"""Exact or estimated BSON sizes, half-open indexed ranges and scan limits."""

from .statistics import populate, measurements, octets
from .terms import IfPresent, Kind, Long, Number, Step, fail, ok, require


class RangeSize:
    def __init__(self, label="range"):
        self.model = populate(label)

    def measure(self, field=None, lower=None, upper=None, estimate=None, *, infer=False, admin=False, **limits):
        m = self.model
        request = {"dataSize": m.database + "." + m.collection, "$db": "admin" if admin else m.database}
        rules = ["wire.frame", "wire.body"]
        rows = list(m.state.data.values())
        if estimate is not None:
            require(type(estimate) is bool, "estimate is boolean")
            request["estimate"] = estimate
        if field is not None:
            require(type(lower) is int and type(upper) is int and lower < upper, "ordered int32 range")
            request.update(keyPattern={field: 1}, min={field: lower}, max={field: upper})
            if not any(i["key"] == {field: 1} for i in m.state.catalog.indexes.values()):
                m.steps.append(Step((*rules, "stats.no_index"), request, fail()))
                return
            if infer:
                request.pop("keyPattern")
            require(all(type(row.get(field)) is int for row in rows), "dense integer keys")
            rules.append("stats.range")
            matches = sorted((row for row in rows if lower <= row[field] < upper), key=lambda r: r[field])
        else:
            require(lower is None and upper is None and not (infer or limits), "bounds require a key")
            matches = rows
        if limits:
            require(set(limits) <= {"maxObjects", "maxSize"}
                    and all(type(v) in (int, Long) and v >= 0 for v in limits.values()), "nonnegative limits")
            rules.append("stats.stop")
            request.update(limits)
        if estimate:
            rules.append("stats.estimate")
            _, avg = measurements(rows, 1)
            sizes = [avg.value] * len(matches)
        else:
            rules.append("stats.exact")
            sizes = [octets(row) for row in matches]
        count = total = 0
        stopped = False
        for size in sizes:
            count += 1
            total += size
            if 0 < limits.get("maxSize", 0) < total or 0 < limits.get("maxObjects", 0) < count:
                stopped = True
                break
        rules.append("stats.bson")
        reply = ok(size=Number(total, True), numObjects=Number(count, True), millis=Kind.NONNEGATIVE,
                   maxReached=True if stopped else IfPresent(False), estimate=IfPresent(bool(estimate)))
        m.steps.append(Step(tuple(rules), request, reply))


def limited(label, **limits):
    r = RangeSize("limits_" + label)
    r.measure("_id", 1, 4, False, **limits)
    r.measure("_id", 1, 4, False, admin=True, **limits)
    r.measure("_id", 1, 4, False)
    r.model.issue({"find": r.model.collection, "sort": {"_id": 1}})
    return r.model.finish()


def boundaries():
    r = RangeSize("boundaries")
    m = r.model
    base = {"dataSize": m.database + "." + m.collection, "$db": m.database, "estimate": False}
    for invalid in ({"min": 1, "max": {"_id": 2}}, {"min": {"_id": 1}, "max": 2},
                    {"min": {"_id": 1}}, {"max": {"_id": 2}}):
        bad_type = next((k for k, value in invalid.items() if type(value) is int), None)
        m.steps.append(Step(("wire.frame", "wire.body", "stats.bounds"), {**base, **invalid}, fail(),
                            invalid_type=bad_type))
    for infer in (False, True):
        r.measure("_id", 1, 2, infer=infer)
        r.measure("_id", 2, 3, infer=infer)
    return m.finish()


def limits():
    return [limited("records", maxObjects=Long(1)), limited("bytes", maxSize=63),
            limited("equal", maxSize=Long(64)), limited("unlimited", maxSize=0, maxObjects=0),
            limited("both", maxSize=63, maxObjects=2), boundaries()]


def histories():
    r = RangeSize()
    m = r.model
    r.measure()
    r.measure("v", 5, 25)
    m.issue({"createIndexes": m.collection, "indexes": [{"key": {"v": 1}, "name": "by_v"}]})
    r.measure("v", 5, 25)
    r.measure("v", 5, 25, True)
    r.measure("v", 15, 35, False)
    r.measure("v", 21, 29)
    m.issue({"dropIndexes": m.collection, "index": "by_v"})
    r.measure("v", 5, 25)
    r.measure()
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    yield m.finish()
