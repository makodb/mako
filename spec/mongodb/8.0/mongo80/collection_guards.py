"""Expected collection identity and the scope of statement numbers."""

from copy import deepcopy
from dataclasses import replace

from . import bulk
from .model import Model
from .terms import Contains, Kind, Long, Number, Step, fail, ok, require


SUITE = "collection-guards"
STATEMENTS = "statement-numbers"
WRITES = ("insert", "update", "delete", "bulkWrite")
VERBS = (*WRITES, "find", "aggregate", "collMod", "createIndexes", "dropIndexes", "renameCollection", "drop")
INDEX = {"key": {"score": 1}, "name": "by_score"}


def describe(m):
    m.issue({"listCollections": 1, "filter": {"name": m.collection}, "nameOnly": not m.state.catalog.exists})
    return m.state.catalog.identity


def inspect(m):
    describe(m)
    if m.state.catalog.exists:
        m.issue({"listIndexes": m.collection})
        m.issue({"find": m.collection, "filter": {}, "sort": {"_id": 1}})


def setup(name, coll="records"):
    m = Model(name, coll, "catalog_" + name)
    m.issue({"insert": coll, "documents": [{"_id": 1, "score": 3}, {"_id": 2, "score": 4}]})
    describe(m)
    return m


def operation(m, verb, *, two=False, sequence=False):
    c = m.collection
    count = 2 if two else 1
    ids = list(range(1, count + 1))
    rows = [{"_id": i + 2, "score": i} for i in ids]
    if verb == "bulkWrite":
        b = bulk.Bulk(m.database, (c,), {0: deepcopy(m.state.data)})
        b.issue([{"insert": 0, "document": row} for row in rows], sequences=sequence)
        m.state.data = b.states[0]
        m.steps.extend(b.steps)
        return
    options = {
        "insert": {"documents": rows},
        "update": {"updates": [{"q": {"_id": i}, "u": {"$inc": {"score": 1}}} for i in ids]},
        "delete": {"deletes": [{"q": {"_id": i}, "limit": 1} for i in ids]},
        "find": {"filter": {}, "sort": {"_id": 1}},
        "aggregate": {"pipeline": [{"$sort": {"_id": 1}}], "cursor": {}},
        "collMod": {"validator": {"score": {"$gt": 0}}},
        "createIndexes": {"indexes": [INDEX]},
        "dropIndexes": {"index": INDEX["name"]},
        "renameCollection": {"to": m.database + ".renamed"},
        "drop": {},
    }[verb]
    arg = m.database + "." + c if verb == "renameCollection" else c
    m.issue({verb: arg, **options}, sequence=next(iter(options)) if sequence else None)


def mismatch(m, token, actual, verb):
    fields = {**fail(361).fields, "db": m.database, "collectionUUID": token,
              "expectedCollection": m.collection, "actualCollection": actual}
    if verb == "bulkWrite":
        row = Contains({**fields, "idx": 0, "n": 0})
        counts = dict.fromkeys(bulk.COUNTS, 0)
        counts["nErrors"] = 1
        return ok(**counts, cursor=Contains({"id": Long(0), "ns": "admin.$cmd.bulkWrite", "firstBatch": [row]}))
    if verb in WRITES:
        # The single-op write path uses the per-item error asserted
        # in the release fixture. The enclosing command ran.
        fields.pop("ok")
        item = Contains({"index": 0, **fields})
        counters = {"nModified": 0} if verb == "update" else {}
        return Contains({"ok": Number(1), "n": 0, **counters, "writeErrors": [item]},
                        ("code", "errmsg", "writeConcernError", "upserted", "cursor"))
    return Contains(fields, ("writeErrors", "cursor", "writeConcernError"))


def guarded(verb, source):
    require(verb in VERBS and source in ("current", "other", "retired"), "collection identity choice")
    name = "guard_" + verb + "_" + source
    m = setup(name)
    other = setup(name, "neighbor")
    if source == "current":
        token, actual = m.state.catalog.identity, m.collection
    elif source == "other":
        token, actual = other.state.catalog.identity, other.collection
    else:
        token, actual = m.state.catalog.identity, None
        m.issue({"drop": m.collection})
        m.issue({"insert": m.collection, "documents": [{"_id": 1, "score": 30}, {"_id": 2, "score": 40}]})
        describe(m)  # A fresh binding must differ from the pre-drop UUID.
    if verb == "dropIndexes":
        operation(m, "createIndexes")
    m.steps.extend(other.steps)
    before = m.collection
    trial = deepcopy(m)
    operation(trial, verb, sequence=verb in WRITES)
    step = trial.steps[-1]
    request = dict(step.request)
    if verb == "bulkWrite":
        request["nsInfo"] = [{**request["nsInfo"][0], "collectionUUID": token}]
    else:
        request["collectionUUID"] = token
    rules = ("identity." + verb.lower(),)
    if source == "current":
        m = trial
        m.steps[-1] = replace(step, request=request, rules=(*step.rules, *rules))
    else:
        framing = tuple(k for k in step.rules if k.startswith("wire.") or k == "bulk.sequences")
        m.steps.append(Step((*framing, *rules), request, mismatch(m, token, actual, verb), step.sequence))
    if verb == "collMod":
        # A failed change must leave this insert admissible.
        m.issue({"insert": m.collection, "documents": [{"_id": 8, "score": -1}]})
    if verb == "renameCollection":
        absent = Model(name, before if source == "current" else "renamed", m.database)
        describe(absent)
        m.steps.extend(absent.steps)
    inspect(m)
    other.steps.clear()
    inspect(other)
    m.steps.extend(other.steps)
    return m.finish()


def histories():
    return [guarded(verb, source) for verb in VERBS for source in ("current", "other", "retired")]


def numbered(verb, label, options, code):
    require(verb in WRITES, "statement write")
    m = setup("stmt_" + verb + "_" + label)
    trial = deepcopy(m)
    operation(trial, verb, two=True, sequence=label in ("base", "mix", "repeat", "both"))
    step = trial.steps[-1]
    request = {**step.request, **options}
    if code is None:
        m = trial
        m.steps[-1] = replace(step, request=request, rules=(*step.rules, "statement.assigned"))
    else:
        rule = "statement.duplicate" if code == 72 else "statement.vector"
        framing = tuple(k for k in step.rules if k.startswith("wire.") or k == "bulk.sequences")
        error = Contains({**fail().fields, "code": Number(code, True) if code else Kind.INTEGER,
                          "errmsg": Kind.NONEMPTY}, ("cursor", "writeErrors", "writeConcernError"))
        m.steps.append(Step((*framing, rule), request, error, step.sequence))
    inspect(m)
    return m.finish()


def statement_histories():
    cases = (("base", {"stmtId": 7}, None), ("pair", {"stmtIds": [1, 2]}, None),
             ("unassigned", {"stmtIds": [-1, -1]}, None), ("mix", {"stmtIds": [-1, 2]}, None),
             ("tail", {"stmtIds": [1, -1]}, None), ("repeat", {"stmtIds": [0, 0]}, 72),
             ("negative", {"stmtIds": [-2, 1]}, 72),
             ("short", {"stmtIds": [1]}, 0), ("long", {"stmtIds": [1, 2, 3]}, 0),
             ("both", {"stmtId": 1, "stmtIds": [1, 2]}, 0))
    return [numbered(verb, label, opts, code) for verb in WRITES for label, opts, code in cases]
