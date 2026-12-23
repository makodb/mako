"""Membership, stable metadata and repeatability on a quiescent database."""

from .model import Model
from .terms import Bind, History, Kind, Ref, Step, ok, require


class DatabaseHash:
    def __init__(self, database="catalog_hash"):
        self.database = database
        self.steps = []
        self.identities = {}
        self.digests = {}
        for name, key in (("base", 1), ("other", 2)):
            m = Model("hash", name, self.database)
            m.issue({"insert": name, "documents": [{"_id": key, "v": key * 100}]})
            m.issue({"listCollections": 1, "filter": {"name": name}, "nameOnly": False})
            self.steps.extend(m.steps)
            self.identities[name] = m.state.catalog.identity

    def saved(self, key):
        if key in self.digests:
            return self.digests[key]
        ref = Ref("digest" + str(len(self.digests)))
        self.digests[key] = ref
        return Bind(ref.name, Kind.CHECKSUM)

    def measure(self, names=None, *, max_time=None):
        request = {"dbHash": 1, "$db": self.database}
        rules = ["wire.frame", "wire.body", "stats.hash"]
        if names is not None:
            require(type(names) is list and all(type(n) is str for n in names), "local collection names")
            request["collections"] = names
            rules.append("stats.select")
        if max_time is not None:
            require(type(max_time) is int and max_time > 0, "positive deadline")
            request["maxTimeMS"] = max_time
        selected = [k for k in self.identities if not names or k in names]
        hashes = {k: self.saved(k) for k in selected}
        ids = {k: self.identities[k] for k in selected}
        if selected:
            whole = self.saved(tuple(selected))
        else:
            rules.append("stats.no_match")
            whole = "d41d8cd98f00b204e9800998ecf8427e"
        reply = ok(host=Kind.NONEMPTY, collections=hashes, uuids=ids, capped=[],
                   timeMillis=Kind.NONNEGATIVE_NUMBER, md5=whole)
        self.steps.append(Step(tuple(rules), request, reply))


def histories():
    m = DatabaseHash()
    m.measure()
    m.measure([], max_time=30000)
    m.measure(["base", "absent"])
    m.measure(["other"])
    m.measure(["base"])
    m.measure(["catalog_hash.base", "missing"])
    m.measure()
    yield History("statistics_hash", tuple(m.steps))
