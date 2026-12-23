"""Published 8.0 encrypted range semantics over an ordered integer test domain.

The numbers here are positions in each test domain. Only field values
and bounds are converted to that domain's BSON type. The unencrypted
_id is always an int32. Membership uses a single candidate in this corpus.
"""

from dataclasses import dataclass

from . import decimal128, queryable as q
from .terms import Long, Millis, require


ORDER = {"$gt": int.__gt__, "$gte": int.__ge__, "$lt": int.__lt__, "$lte": int.__le__,
         "$eq": int.__eq__, "$in": int.__eq__}
MINIMUM = "must be greater than the range minimum"
LOW = "value must be greater than or equal to the minimum value"
WRONG = "Cannot encrypt element"
TYPES = ("Date", "Decimal", "DecimalPrecision", "Double", "DoublePrecision", "Int", "Long")


@dataclass(frozen=True)
class Domain:
    name: str

    def __post_init__(self):
        require(self.name in TYPES, "published range domain")

    @property
    def bson(self):
        return self.name.removesuffix("Precision").lower()

    @property
    def bounded(self):
        return self.name not in ("Double", "Decimal")

    @property
    def fractional(self):
        return self.bson in ("double", "decimal")

    @property
    def path(self):
        return "encrypted" + self.name + ("" if self.bounded else "NoPrecision")

    @property
    def source(self):
        return q.vault.ROOT + "fle2v2-Rangev2-" + self.name + "-Correctness.json"

    def value(self, n, *, wrong=False):
        require(type(n) is int, "integer position in test domain")
        if wrong:
            return n if self.fractional else float(n)
        if self.bson == "decimal":
            return decimal128.parse(str(n) if n < 0 else f"{n}.0")
        return {"int": int, "long": Long, "date": Millis, "double": float}[self.bson](n)

    def doc(self, n, *, wrong=False):
        return {"_id": n, self.path: self.value(n, wrong=wrong)}

    def options(self):
        opts = {"trimFactor": 1, "sparsity": Long(1)}
        if self.bounded:
            opts.update(min=self.value(0), max=self.value(200))
            if self.fractional:
                opts.update(precision=2)
        return opts

    def fields(self):
        queries = {"queryType": "range", "contention": Long(0), **self.options()}
        return {"fields": [{"keyId": q.FIRST, "path": self.path, "bsonType": self.bson, "queries": queries}]}


class WholeValues(Domain):
    """The CRUD and prose examples use exponent-zero decimal data."""

    def value(self, n, *, wrong=False):
        if self.bson == "decimal" and not wrong:
            require(type(n) is int, "integer position in test domain")
            return decimal128.parse(str(n))
        return super().value(n, wrong=wrong)

    def fields(self):
        return Domain(self.name).fields()


@dataclass(frozen=True)
class Predicate:
    terms: tuple
    wrong_type: bool = False

    def __post_init__(self):
        ops = [op for op, _ in self.terms]
        require(len(ops) <= 2 and all(op in ORDER and type(n) is int for op, n in self.terms)
                and (len(ops) < 2 or ops[0] in ("$gt", "$gte") and ops[1] in ("$lt", "$lte")),
                "expected a single predicate or lower and upper bound")

    def error(self, domain):
        if self.wrong_type:
            return "value type is a date" if domain.bson == "date" else "field type is not supported"
        if domain.bounded:
            if ("$lt", 0) in self.terms:
                return MINIMUM
            if ("$gt", 200) in self.terms:
                return "must be less than the range max" + ("" if domain.fractional else "imum")
        return None

    def select(self, domain, positions):
        require(not self.error(domain), "invalid range query has no result")
        return [domain.doc(n) for n in sorted(positions) if all(ORDER[op](n, v) for op, v in self.terms)]

    def filter(self, domain):
        if not self.terms:
            return {}
        values = {op: domain.value(n, wrong=self.wrong_type) for op, n in self.terms}
        if "$in" in values:
            values["$in"] = [values["$in"]]
        return {domain.path: values.get("$eq", values)}

    def expression(self, domain):
        """Explicit Match Expression. Equality is the closed singleton interval."""
        require(self.terms and not self.wrong_type, "range expression needs typed bounds")
        terms = self.terms
        op, n = terms[0]
        if op in ("$eq", "$in"):
            terms = (("$gte", n), ("$lte", n))
        return {"$and": [{domain.path: {op: domain.value(n)}} for op, n in terms]}


@dataclass(frozen=True)
class Scenario:
    label: str
    mode: str
    queries: tuple
    inputs: tuple = (0, 1)
    insert_error: str = ""

    def __post_init__(self):
        require(self.mode in ("find", "aggregate", "insertOne")
                and bool(self.insert_error) == (self.mode == "insertOne") == (not self.queries),
                "result or rejected insert")


def scenarios(domain):
    """Build the ordered source suite without importing any test results."""
    def case(label, *queries):
        return Scenario(mode.capitalize() + " with " + label, mode, tuple(Predicate(t) for t in queries))

    for mode in ("find", "aggregate"):
        if mode == "find":
            yield case("$gt", (("$gt", 0),))
        yield case("$gte", (("$gte", 0),))
        yield case("$gt with no results", (("$gt", 1),))
        yield case("$lt", (("$lt", 1),))
        yield case("$lte", (("$lte", 1),))
        if domain.bounded:
            yield case("$lt below min", (("$lt", 0),))
            yield case("$gt above max", (("$gt", 200),))
        yield case("$gt and $lt", (("$gt", 0), ("$lt", 2)))
        yield case("equality", (("$eq", 0),), (("$eq", 1),))
        if domain.bounded:
            yield case("full range", (("$gte", 0), ("$lte", 200)))
        yield case("$in", (("$in", 0),))
        if domain.bounded and mode == "find":
            yield Scenario("Insert out of range", "insertOne", (), (-1,), LOW)
            yield Scenario("Insert min and max", "find", (Predicate(()),), (0, 200))

    wrong = "Int" if domain.fractional else "Double"
    yield Scenario("Wrong type: Insert " + wrong, "insertOne", (), (0,), WRONG)
    yield Scenario("Wrong type: Find " + wrong, "find", (Predicate((("$gte", 0),), True),), ())
