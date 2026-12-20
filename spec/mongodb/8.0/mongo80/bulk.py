"""MongoDB 8.0 multi-namespace bulkWrite, using independent ordinary writes."""

from copy import deepcopy
from dataclasses import dataclass, field

from . import writes
from .model import Model
from .query import fields, nat
from .terms import Bag, Bind, Contains, History, Kind, Long, Number, Ref, Step, ok, require

COUNTS = ("nErrors", "nInserted", "nMatched", "nModified", "nUpserted", "nDeleted")
ENVELOPE = ("wire.frame", "wire.body")


def item(data, op, index, counts, rules):
    kind = next(iter(op))
    result = {"ok": Number(1), "idx": index}
    absent = ["code", "errmsg", "nModified", "upserted"]
    if kind == "insert":
        fields(op, ["insert", "document"])
        doc = op["document"]
        reply = writes.insert(data, {"insert": "c", "documents": [doc]}, set()).fields
        if "writeErrors" in reply:
            counts["nErrors"] += 1
            rules.add("bulk.duplicate")
            return Contains({"ok": Number(0), "idx": index, "n": 0, "code": 11000,
                             "errmsg": Kind.NONEMPTY, "keyPattern": {"_id": 1},
                             "keyValue": {"_id": doc["_id"]}})
        result["n"] = 1
        counts["nInserted"] += 1
    elif kind == "update":
        fields(op, ["update", "filter", "updateMods"], ["multi", "upsert"])
        change = {"q": op["filter"], "u": op["updateMods"], "multi": op.get("multi", False),
                  "upsert": op.get("upsert", False)}
        require(not (change["upsert"] and change["multi"]), "only single upserts")
        if type(op["updateMods"]) is list:
            rules.add("bulk.pipeline")
        elif not any(k.startswith("$") for k in op["updateMods"]):
            rules.add("bulk.replace")
        reply = writes.update(data, {"update": "c", "updates": [change]}, set()).fields
        modified = reply["nModified"].value
        counts["nModified"] += modified
        result["nModified"] = modified
        absent.remove("nModified")
        if reply.get("upserted"):
            rules.add("bulk.upsert")
            counts["nUpserted"] += 1
            result["upserted"] = {"_id": reply["upserted"][0].fields["_id"]}
            absent.remove("upserted")
            # libmongoc copies this to updateResults[i].matchedCount.
            # Its 8.0 upsert examples require one here and zero in nMatched.
            result["n"] = 1
        else:
            result["n"] = reply["n"].value
            counts["nMatched"] += result["n"]
    else:
        fields(op, ["delete", "filter"], ["multi"])
        multi = op.get("multi", False)
        require(type(multi) is bool, "expected boolean multi")
        change = {"q": op["filter"], "limit": int(not multi)}
        reply = writes.delete(data, {"delete": "c", "deletes": [change]}, set()).fields
        result["n"] = reply["n"].value
        counts["nDeleted"] += result["n"]
    return Contains(result, tuple(absent))


def transition(states, namespace_count, operations, ordered, rules):
    """Compute a fresh state and unfiltered indexed outcomes before pagination."""
    require(operations and all(type(op) is dict and op for op in operations), "nonempty operations")
    require(ordered is None or type(ordered) is bool, "ordered must be boolean")
    used = set()
    independent = set()
    for op in operations:
        kind = next(iter(op))
        require(kind in ("insert", "update", "delete"), "unknown operation")
        ns = nat(op[kind])
        require(ns < namespace_count, "unbound namespace index")
        used.add(ns)
        if ordered is False:
            require(kind == "insert", "only independent unordered inserts")
            key = (ns, op["document"]["_id"])
            require(key not in independent or key[1] in states.get(ns, {}), "unordered conflict")
            independent.add(key)
    require(used == set(range(namespace_count)), "use every declared namespace")
    data = deepcopy(states)
    counts = dict.fromkeys(COUNTS, 0)
    results = []
    for i, op in enumerate(operations):
        source = data.setdefault(op[next(iter(op))], {})
        outcome = item(source, op, i, counts, rules)
        failed = "code" in outcome.fields
        results.append(outcome)
        if failed and ordered is not False:
            break
    return data, counts, results


@dataclass
class Bulk:
    database: str
    names: tuple = ("alpha", "beta")
    states: dict = field(default_factory=dict)
    steps: list = field(default_factory=list)

    def issue(self, operations, *, ordered=None, errors_only=None, batch_size=None, sequences=True):
        require(errors_only is None or type(errors_only) is bool, "errorsOnly must be boolean")
        info = [{"ns": self.database + "." + name} for name in self.names]
        body = {"bulkWrite": 1, "ops": deepcopy(operations), "nsInfo": info}
        rules = {*ENVELOPE, "bulk.request", "bulk.results"}
        if sequences:
            rules.add("bulk.sequences")
        if ordered is not None:
            body["ordered"] = ordered
        rules.add("bulk.unordered" if ordered is False else "bulk.ordered")
        if errors_only is not None:
            body["errorsOnly"] = errors_only
            rules.add("bulk.errors")
        data, counts, results = transition(self.states, len(self.names), operations, ordered, rules)
        if errors_only:
            results = [outcome for outcome in results if "code" in outcome.fields]

        next_batch = None
        if batch_size is not None:
            require(ordered is not False and 0 < nat(batch_size) < len(results), "cursor bound")
            rules.add("bulk.cursor")
            body["cursor"] = {"batchSize": batch_size}
            first, next_batch = results[:batch_size], results[batch_size:]
            handle = "bulk" + str(len(self.steps))
            cursor_id = Bind(handle, Kind.LIVE_CURSOR)
        else:
            first, cursor_id = Bag(results), Long(0)
        cursor = Contains({"id": cursor_id, "ns": "admin.$cmd.bulkWrite", "firstBatch": first})
        body["$db"] = "admin"
        self.steps.append(Step(tuple(sorted(rules)), body, ok(cursor=cursor, **counts),
                               ("ops", "nsInfo") if sequences else None))
        if next_batch is not None:
            request = {"getMore": Ref(handle), "collection": "$cmd.bulkWrite", "$db": "admin"}
            cursor = Contains({"id": Long(0), "ns": "admin.$cmd.bulkWrite", "nextBatch": next_batch})
            self.steps.append(Step((*ENVELOPE, "bulk.cursor"), request, ok(cursor=cursor)))
        self.states = data

    def finish(self):
        # Observe all namespaces even if ordered execution stopped early.
        for i, name in enumerate(self.names):
            reader = Model("read", name, self.database)
            reader.state.data = deepcopy(self.states.get(i, {}))
            reader.issue({"find": name, "sort": {"_id": 1}})
            self.steps.extend(reader.finish().steps)
        return History(self.database, tuple(self.steps))


def histories():
    m = Bulk("bulk_changes")
    m.issue([
        {"insert": 0, "document": {"_id": 1, "v": 3}},
        {"insert": 1, "document": {"_id": 1, "v": 5}},
        {"insert": 0, "document": {"_id": 2, "v": 3}},
        {"update": 0, "filter": {"v": 3}, "updateMods": {"$inc": {"v": 1}}, "multi": True},
        {"update": 1, "filter": {"_id": 1}, "updateMods": {"$set": {"v": 5}}},
        {"update": 1, "filter": {"_id": 4}, "updateMods": {"$inc": {"v": 8}}, "upsert": True},
        {"delete": 0, "filter": {"_id": 2}, "multi": False},
        {"update": 1, "filter": {"_id": 6}, "updateMods": {"v": 9}, "upsert": True},
        {"update": 1, "filter": {}, "updateMods": [{"$set": {"copy": "$v"}}], "multi": True},
    ], batch_size=2)
    yield m.finish()

    for ordered in (True, False):
        for errors_only in (True, False):
            m = Bulk(f"bulk_failure_{int(ordered)}_{int(errors_only)}")
            m.issue([{"insert": 0, "document": {"_id": 1}},
                     {"insert": 1, "document": {"_id": 1}}], errors_only=True, sequences=False)
            m.issue([{"insert": 0, "document": {"_id": 2}},
                     {"insert": 1, "document": {"_id": 1}},
                     {"insert": 0, "document": {"_id": 1}},
                     {"insert": 1, "document": {"_id": 3}}],
                    ordered=ordered, errors_only=errors_only)
            yield m.finish()
