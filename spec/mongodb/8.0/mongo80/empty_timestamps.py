"""Empty timestamp substitution across ordinary and time series writes."""

from dataclasses import dataclass, field, replace

from . import bulk, measurements
from .placement import cursor
from .terms import Bind, Contains, History, Kind, Millis, Ref, Step, Timestamp, ok, require

SUITE = "empty-timestamps"
OPTION = "bypassEmptyTsReplacement"
ZERO = Timestamp(0)
COLL = "rows"
FRAME = ("wire.frame", "wire.body")
FORMS = ("replace", "modifier", "pipeline")


def change(form, value):
    require(form in FORMS, "recognized update form")
    if form == "replace":
        return {"a": value}
    op = {"$set": {"a": value}}
    return op if form == "modifier" else [op]


def label(enabled):
    return {True: "on", False: "off", None: "default"}[enabled]


@dataclass
class Case:
    name: str
    enabled: bool | None
    steps: list = field(default_factory=list)

    @property
    def db(self):
        return "catalog_ts_" + self.name + "_" + label(self.enabled)

    @property
    def options(self):
        return {} if self.enabled is None else {OPTION: self.enabled}

    def add(self, request, expected, *, rule="zero.write"):
        self.steps.append(Step((*FRAME, rule), {**request, "$db": self.db}, expected))

    def read(self, rows):
        query = {"find": COLL, "filter": {}, "sort": {"_id": 1}}
        self.add(query, cursor(rows, self.db + "." + COLL), rule="zero.read")

    def value(self, form="replace"):
        return Kind.LOGICAL_TIME if form == "replace" and not self.enabled else ZERO

    def finish(self):
        return History(self.db, tuple(self.steps))


def insertion(enabled, *, suffix=""):
    c = Case("insert" + suffix, enabled)
    rows = [{"_id": 1, "a": ZERO}, {"_id": 2, "a": Timestamp(1)}]
    c.add({"insert": COLL, "documents": rows, **c.options}, ok(n=2))
    c.read([{"_id": 1, "a": c.value()}, rows[1]])
    return c.finish()


def update(verb, form, upsert, enabled, *, suffix=""):
    require(verb in ("findAndModify", "update"), "single update")
    c = Case(verb + "_" + form + ("_upsert" if upsert else "") + suffix, enabled)
    if not upsert:
        c.add({"insert": COLL, "documents": [{"_id": 1, "a": 7}]}, ok(n=1))
    post = {"_id": 1, "a": c.value(form)}
    if verb == "update":
        op = {"q": {"_id": 1}, "u": change(form, ZERO), "upsert": upsert}
        result = {"upserted": [Contains({"index": 0, "_id": 1})]} if upsert else {}
        c.add({"update": COLL, "updates": [op], **c.options}, ok(n=1, nModified=int(not upsert), **result))
    else:
        request = {"findAndModify": COLL, "query": {"_id": 1}, "update": change(form, ZERO),
                   "upsert": upsert, "new": True, **c.options}
        status = {"n": 1, "updatedExisting": not upsert}
        if upsert:
            status["upserted"] = 1
        returned = dict(post)
        if post["a"] is Kind.LOGICAL_TIME:
            returned["a"] = Bind("generated", Kind.LOGICAL_TIME)
            post["a"] = Ref("generated", Kind.LOGICAL_TIME)
        c.add(request, ok(value=returned, lastErrorObject=Contains(status)))
    c.read([post])
    return c.finish()


def identifier(enabled):
    c = Case("identity", enabled)
    initial = {"_id": ZERO, "a": 9}
    c.add({"insert": COLL, "documents": [initial], OPTION: True}, ok(n=1))
    c.read([initial])
    op = {"q": {"_id": ZERO}, "u": {"_id": ZERO, "a": ZERO}}
    c.add({"update": COLL, "updates": [op], **c.options}, ok(n=1, nModified=1))
    c.add({"find": COLL, "filter": {"_id": ZERO}},
          cursor([{"_id": ZERO, "a": c.value()}], c.db + "." + COLL), rule="zero.read")
    return c.finish()


def multi(enabled, *, suffix="", sequences=True):
    c = Case("bulk" + suffix, enabled)
    seed = [{"_id": i, "a": 7} for i in (2, 4, 6)]
    c.add({"insert": COLL, "documents": seed}, ok(n=3))
    forms = ("replace", "replace", "modifier", "modifier", "pipeline", "pipeline")

    def operations(value):
        inserts = [{"insert": 0, "document": {"_id": 1, "a": value}}]
        return inserts + [{"update": 0, "filter": {"_id": i}, "updateMods": change(form, value),
                           "upsert": i % 2 == 1} for i, form in enumerate(forms, 2)]

    # Derive the ordinary counts and item results using a literal different
    # from the seed. The value cannot affect selection or identifiers here.
    b = bulk.Bulk(c.db, (COLL,), {0: {row["_id"]: row for row in seed}})
    b.issue(operations(99), ordered=True, sequences=sequences)
    command, = b.steps
    request = {**command.request, "ops": operations(ZERO), **c.options}
    c.steps.append(replace(command, request=request, rules=(*command.rules, "zero.bulk")))
    c.read([{"_id": i, "a": c.value(form)} for i, form in enumerate(("replace", *forms), 1)])
    return c.finish()


def series(enabled):
    s = measurements.Series("empty_" + label(enabled))
    s.create(measurements.META)
    rows = [{"_id": i, "time": Millis(100 * i), "meta": ZERO if i == 1 else i, "a": ZERO}
            for i in (1, 2)]
    s.step("zero.series", {"insert": s.name, "documents": rows, OPTION: enabled}, ok(n=2))
    s.rows = rows
    s.find()
    entry = {"q": {"meta": 2}, "u": {"$set": {"meta": ZERO}}, "multi": True}
    s.step("zero.series", {"update": s.name, "updates": [entry], OPTION: enabled}, ok(n=1, nModified=1))
    s.rows = [{**row, "meta": ZERO} for row in rows]
    s.find()
    return s.finish()


def histories():
    for enabled in (False, True, None):
        yield insertion(enabled)
        yield identifier(enabled)
        for verb in ("update", "findAndModify"):
            for form in FORMS:
                for upsert in (False, True):
                    yield update(verb, form, upsert, enabled)
        yield multi(enabled)
        if enabled is not None:
            yield series(enabled)
