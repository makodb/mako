"""Ordinary unique compound keys with a scalar prefix and a scalar or array suffix."""

from .collection_schedule import CollectionSchedule
from .terms import Bag, Contains, Kind, Long, Number, OrderedDocument, ok


SUITE = "compound-unique"
KEY = {"tenant": 1, "slot": 1}
INDEX = {"name": "tenant_slot", "key": KEY, "unique": True}


def document(identifier, tenant, slot):
    return {"_id": identifier, "tenant": tenant, "slot": slot}


def keys(row):
    """Repeated suffixes in one document contribute just one entry per pair."""
    suffix = row["slot"]
    return {(row["tenant"], v) for v in (suffix if type(suffix) is list else [suffix])}


def collision(row, stored):
    return any(row["_id"] != other["_id"] and keys(row) & keys(other) for other in stored.values())


def duplicate(position, accepted, *, update=False):
    reason = Contains({"index": position, "code": 11000, "errmsg": Kind.NONEMPTY})
    counts = {"n": accepted, **({"nModified": 0} if update else {})}
    return Contains({"ok": Number(1), **counts, "writeErrors": [reason]},
                    ("writeConcernError", "upserted", "code", "errmsg"))


class Trial(CollectionSchedule):
    def __init__(self, label, driver, rows):
        super().__init__("tuple", "uq", label, driver)
        self.stored = {r["_id"]: r for r in rows}
        self.active = False
        self.load(rows)

    def build(self):
        self.active = not any(collision(r, self.stored) for r in self.stored.values())
        rejected = Contains({"ok": Number(0), "code": 11000, "errmsg": Kind.NONEMPTY}, ("writeErrors",))
        reply = ok(numIndexesBefore=1, numIndexesAfter=2) if self.active else rejected
        self.issue("build", {"createIndexes": self.table, "indexes": [INDEX]}, reply, error=not self.active)
        indexes = [Contains({"name": "_id_", "key": {"_id": 1}}, ("ns",))]
        if self.active:
            indexes.append(Contains({**INDEX, "key": OrderedDocument(KEY)}, ("ns",)))
        self.issue("catalog", {"listIndexes": self.table, "cursor": {}},
                   ok(cursor=Contains({"id": Long(0), "ns": "contract." + self.table, "firstBatch": Bag(indexes)})))
        self.read()

    def insert(self, rows):
        for position, row in enumerate(rows):
            if self.active and collision(row, self.stored):
                reply = duplicate(position, position)
                break
            self.stored[row["_id"]] = row
        else:
            reply = ok(n=len(rows))
        self.issue("insert", {"insert": self.table, "documents": rows}, reply)
        self.read()

    def update(self, identifier, slot):
        change = {"q": {"_id": identifier}, "u": {"$set": {"slot": slot}}}
        previous = self.stored[identifier]
        candidate = {**previous, "slot": slot}
        if self.active and collision(candidate, self.stored):
            reply = duplicate(0, 0, update=True)
        else:
            reply = ok(n=1, nModified=int(previous != candidate))
            self.stored[identifier] = candidate
        self.issue("update", {"update": self.table, "updates": [change]}, reply)
        self.read()

    def read(self):
        result = [self.stored[i] for i in sorted(self.stored)]
        self.issue("read", {"find": self.table, "sort": {"_id": 1}},
                   ok(cursor=Contains({"id": Long(0), "ns": "contract." + self.table, "firstBatch": result})))


def histories(*, driver):
    trial = Trial("write", driver, [document(1, "a", 1), document(2, "b", 1)])
    trial.build()
    # Keep the prefix, reject the duplicate, and skip the last item.
    trial.insert([document(3, "a", 2), document(4, "a", 1), document(5, "a", 3)])
    trial.insert([document(5, "a", [3, 3, 4]), document(6, "b", [3, 4])])
    trial.update(3, [5, 4])
    trial.insert([document(7, "a", 5)])
    trial.update(3, 2)
    trial.update(3, 6)
    trial.insert([document(8, "a", 2)])
    yield trial.finish()

    trial = Trial("build", driver, [document(1, "a", [1, 1, 2]), document(2, "a", 2)])
    trial.build()
    trial.update(2, 3)
    trial.build()
    trial.insert([document(3, "a", 1)])
    yield trial.finish()
