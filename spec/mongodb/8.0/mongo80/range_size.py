"""Byte totals for indexed ranges strictly between stored key values."""

from .statistics import populate, measurements, octets
from .terms import Bind, ByteCount, Kind, Ref, Step, fail, require


class RangeSize:
    def __init__(self):
        self.model = populate("range")
        self.label = None

    def measure(self, field=None, lower=None, upper=None, estimate=None):
        m = self.model
        request = {"dataSize": m.database + "." + m.collection, "$db": m.database}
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
            require(all(type(row.get(field)) is int and row[field] not in (lower, upper) for row in rows),
                    "no key at a range boundary")
            rules.append("stats.range")
            matches = [row for row in rows if lower < row[field] < upper]
        else:
            require(lower is None and upper is None, "bounds require a key")
            matches = rows
        if estimate:
            rules.append("stats.estimate")
            _, avg = measurements(rows, 1)
            total = avg.value * len(matches)
        else:
            rules.append("stats.exact")
            total = sum(octets(row) for row in matches)
        label = self.label or Bind("byteField", Kind.NONEMPTY)
        rules.append("stats.bson")
        m.steps.append(Step(tuple(rules), request, ByteCount(label, total)))
        self.label = Ref(label.name)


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
