"""MongoDB 8.0 multi-namespace bulkWrite, using independent ordinary writes."""

from copy import deepcopy
from dataclasses import dataclass, field

from . import writes
from .model import Model
from .query import fields, nat
from .terms import Bag, Bind, Contains, History, Kind, Long, Number, Ref, Step, ok, require

COUNTS = ("nErrors", "nInserted", "nMatched", "nModified", "nUpserted", "nDeleted")
ENVELOPE = ("wire.frame", "wire.body")


def options(opts, rules):
    fields(opts, [], ["let", "bypassDocumentValidation", "comment", "maxTimeMS"])
    if "let" in opts:
        spec = opts["let"]
        require(type(spec) is dict and spec and all(type(v) is int for v in spec.values()),
                "integer bulk constants")
        writes.variables(opts, set())
        rules.add("bulk.let")
    if "bypassDocumentValidation" in opts:
        require(type(opts["bypassDocumentValidation"]) is bool, "boolean validation choice")
        rules.add("bulk.bypass")
    if "comment" in opts:
        require(type(opts["comment"]) in (dict, str), "document or string comment")
        writes.validate(opts["comment"])
        rules.add("bulk.comment")
    if "maxTimeMS" in opts:
        require(nat(opts["maxTimeMS"]) == 0, "unbounded bulk execution")
        rules.add("bulk.unbounded")
    return {"let": opts["let"]} if "let" in opts else {}


def validation_failure(reply, index, counts, rules):
    [error] = reply["writeErrors"]
    require(error.fields["code"].value == 121, "only a rejected validator")
    counts["nErrors"] += 1
    rules.add("bulk.validation")
    return Contains({"ok": Number(0), "idx": index, "n": 0, "code": 121, "errmsg": Kind.NONEMPTY})


def unbound_delete(op, scope):
    """The published unbound variable in a single-document delete."""
    return (op.get("multi", False) is False and "id2" not in scope.get("let", {})
            and op.get("filter") == {"$expr": {"$eq": ["$_id", "$$id2"]}})


def item(data, op, index, counts, rules, scope, reject):
    kind = next(iter(op))
    result = {"ok": Number(1), "idx": index}
    absent = ["code", "errmsg", "nModified", "upserted"]
    if "hint" in op:
        hint = op["hint"]
        require(hint == "_id_" or (hint == {"_id": 1} and type(hint["_id"]) is int),
                "existing primary index hint")
        rules.add("bulk.hint")
    if "collation" in op:
        rules.add("bulk.collation")
    if kind == "insert":
        fields(op, ["insert", "document"])
        doc = op["document"]
        reply = writes.insert(data, {"insert": "c", "documents": [doc]}, set(), reject).fields
        if "writeErrors" in reply:
            if reply["writeErrors"][0].fields["code"].value != 11000:
                return validation_failure(reply, index, counts, rules)
            counts["nErrors"] += 1
            rules.add("bulk.duplicate")
            return Contains({"ok": Number(0), "idx": index, "n": 0, "code": 11000,
                             "errmsg": Kind.NONEMPTY, "keyPattern": {"_id": 1},
                             "keyValue": {"_id": doc["_id"]}})
        result["n"] = 1
        counts["nInserted"] += 1
    elif kind == "update":
        fields(op, ["update", "filter", "updateMods"],
               ["multi", "upsert", "upsertSupplied", "sort", "arrayFilters", "hint", "constants", "collation"])
        change = {"q": op["filter"], "u": op["updateMods"], "multi": op.get("multi", False),
                  "upsert": op.get("upsert", False)}
        if change["upsert"] and change["multi"]:
            rules.add("bulk.multi_upsert")
        for key in ("collation", "sort", "arrayFilters", "constants", "upsertSupplied"):
            if key in op:
                change["c" if key == "constants" else key] = op[key]
        if "arrayFilters" in op:
            rules.add("bulk.arrays")
        if "sort" in op:
            rules.add("bulk.sort")
        if "constants" in op:
            rules.add("bulk.constants")
        if type(op["updateMods"]) is list:
            rules.add("bulk.pipeline")
        elif not any(k.startswith("$") for k in op["updateMods"]):
            rules.add("bulk.replace")
        changes = set()
        reply = writes.update(data, {"update": "c", "updates": [change], **scope}, changes, reject).fields
        if "update.null_id" in changes:
            rules.add("bulk.null_id")
        if "writeErrors" in reply:
            if "update.unbound_filter" in changes:
                rules.add("bulk.unbound_filter")
                counts["nErrors"] += 1
                return Contains({"ok": Number(0), "idx": index, "n": 0, "nModified": 0,
                                 "code": 2, "errmsg": Kind.NONEMPTY}, ("upserted",))
            if op.get("upsertSupplied") and reply["writeErrors"][0].fields["code"].value == 9:
                rules.add("bulk.supplied_error")
                counts["nErrors"] += 1
                return Contains({"ok": Number(0), "idx": index, "n": 0, "nModified": 0,
                                 "code": 9, "errmsg": Kind.NONEMPTY}, ("upserted",))
            return validation_failure(reply, index, counts, rules)
        if op.get("upsertSupplied"):
            rules.add("bulk.supplied")
        modified = reply["nModified"].value
        counts["nModified"] += modified
        result["nModified"] = modified
        absent.remove("nModified")
        if reply.get("upserted"):
            if not change["multi"]:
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
        fields(op, ["delete", "filter"], ["multi", "hint", "collation"])
        multi = op.get("multi", False)
        require(type(multi) is bool, "expected boolean multi")
        if unbound_delete(op, scope):
            require(set(op) <= {"delete", "filter", "multi"}, "isolated variable error")
            rules.add("bulk.unbound")
            counts["nErrors"] += 1
            return Contains({"ok": Number(0), "idx": index, "code": 17276, "errmsg": Kind.NONEMPTY})
        change = {"q": op["filter"], "limit": int(not multi)}
        if "collation" in op:
            change["collation"] = op["collation"]
        reply = writes.delete(data, {"delete": "c", "deletes": [change], **scope}, set()).fields
        result["n"] = reply["n"].value
        counts["nDeleted"] += result["n"]
    return Contains(result, tuple(absent))


def transition(states, namespace_count, operations, ordered, rules, opts=None, catalogs=None):
    """Compute a fresh state and unfiltered indexed outcomes before pagination."""
    require(operations and all(type(op) is dict and op for op in operations), "nonempty operations")
    require(ordered is None or type(ordered) is bool, "ordered must be boolean")
    scope = options({} if opts is None else opts, rules)
    used = set()
    independent = set()
    for op in operations:
        kind = next(iter(op))
        require(kind in ("insert", "update", "delete"), "unknown operation")
        ns = nat(op[kind])
        require(ns < namespace_count, "unbound namespace index")
        used.add(ns)
        if ordered is False:
            if kind == "update":
                supplied = op.get("upsertSupplied") is True and op.get("multi", False) is False
                modifier = (op.get("upsert") is True and type(op.get("updateMods")) is dict
                            and set(op["updateMods"]) in ({"$set"}, {"$inc"}))
                require(next(iter(operations[0])) == "update" and "filter" in op
                        and (supplied or modifier), "independent point upserts only")
                key = (ns, writes.independent_key(op["filter"]))
                require(key not in independent, "unordered upsert conflict")
            elif kind == "delete":
                require(next(iter(operations[0])) == "delete", "unordered operation families cannot mix")
                if unbound_delete(op, scope):
                    continue
                query = op["filter"]
                require(type(query) is dict and set(query) == {"_id"} and type(query["_id"]) is int
                        and op.get("multi", False) is False, "independent point deletes only")
                key = (ns, query["_id"])
                require(key not in independent, "unordered delete conflict")
            else:
                require(kind == "insert" and next(iter(operations[0])) == "insert",
                        "independent unordered writes")
                key = (ns, op["document"]["_id"])
                require(key not in independent or key[1] in states.get(ns, {}), "unordered conflict")
            independent.add(key)
    require(used == set(range(namespace_count)), "use every declared namespace")
    data = deepcopy(states)
    counts = dict.fromkeys(COUNTS, 0)
    results = []
    for i, op in enumerate(operations):
        ns = op[next(iter(op))]
        source = data.setdefault(ns, {})
        reject = None
        if catalogs and ns in catalogs:
            catalog = catalogs[ns]
            require(set(catalog.indexes) == {"_id_"} and catalog.validator is not None,
                    "only validator and primary index")
            reject = catalog.constraint(source, set(), (opts or {}).get("bypassDocumentValidation", False))
            rules.add("bulk.validation")
        outcome = item(source, op, i, counts, rules, scope, reject)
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
    catalogs: dict = field(default_factory=dict)

    def validate_collection(self, index, validator):
        require(not self.states and index not in self.catalogs, "create validated collection before writes")
        model = Model("setup", self.names[index], self.database)
        model.issue({"create": model.collection, "validator": validator})
        self.catalogs[index] = model.state.catalog
        self.steps.extend(model.finish().steps)

    def issue(self, operations, *, ordered=None, errors_only=None, batch_size=None, sequences=True, **opts):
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
        data, counts, results = transition(self.states, len(self.names), operations, ordered, rules, opts, self.catalogs)
        body.update(deepcopy(opts))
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

    def read(self):
        # Observe all namespaces even if ordered execution stopped early.
        for i, name in enumerate(self.names):
            reader = Model("read", name, self.database)
            reader.state.data = deepcopy(self.states.get(i, {}))
            reader.issue({"find": name, "sort": {"_id": 1}})
            self.steps.extend(reader.finish().steps)

    def finish(self):
        self.read()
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


def option_histories():
    m = Bulk("catalog_bulk_checks", ("items",))
    m.validate_collection(0, {"name": {"$type": "string"}})
    good = {"insert": 0, "document": {"_id": 1, "name": "one"}}
    bad = {"insert": 0, "document": {"_id": 2, "name": 2}}
    skipped = {"insert": 0, "document": {"_id": 3, "name": "three"}}
    change = {"update": 0, "filter": {"_id": 1}, "updateMods": {"$set": {"name": 9}}}
    m.issue([good, bad, skipped], bypassDocumentValidation=False)
    m.issue([bad], bypassDocumentValidation=True)
    m.issue([change, skipped], errors_only=True)
    yield m.finish()

    m = Bulk("bulk_choices", ("items",))
    m.issue([{"insert": 0, "document": {"_id": i, "array": [i, 4, 1], "word": word}}
             for i, word in enumerate(("café", "cafe", "tea", "TEA"), 1)],
            bypassDocumentValidation=False, comment={"step": "seed"}, maxTimeMS=0)
    m.issue([
        {"update": 0, "filter": {}, "multi": True, "updateMods": {"$set": {"array.$[part]": 9}},
         "arrayFilters": [{"part": {"$gte": 3}}], "hint": {"_id": 1}},
        {"update": 0, "filter": {"word": "CAFE"}, "collation": {"locale": "fr", "strength": 1},
         "multi": True, "updateMods": {"$set": {"selected": True}}},
        {"update": 0, "filter": {"selected": True}, "sort": {"_id": -1}, "hint": "_id_",
         "updateMods": {"$inc": {"score": 2}}},
        {"delete": 0, "filter": {"word": "Tea"}, "multi": True, "hint": {"_id": 1},
         "collation": {"locale": "fr", "strength": 2}},
    ], batch_size=2, bypassDocumentValidation=True, comment="apply")
    yield m.finish()

    m = Bulk("bulk_constants", ("items",))
    m.issue([{"insert": 0, "document": {"_id": i, "x": i}} for i in range(1, 5)])
    m.issue([{"update": 0, "filter": {"$expr": {"$eq": ["$_id", "$$u"]}},
              "updateMods": [{"$set": {"x": "$$amount"}}]},
             {"delete": 0, "filter": {"$expr": {"$eq": ["$_id", "$$d"]}}}],
            let={"u": 1, "d": 2, "amount": 8})
    m.issue([{"update": 0, "filter": {"_id": i}, "constants": {"amount": i + 20},
              "updateMods": [{"$set": {"x": "$$amount"}}]} for i in (1, 3)])
    m.issue([{"update": 0, "filter": {}, "sort": {"_id": -1}, "updateMods": {"winner": True}}])
    yield m.finish()
