"""Finite interval partitions for explicit and automatic aggregation buckets."""

from math import isfinite

from .accumulators import fold
from .expressions import MISSING, value
from .predicate import NUMBERS
from .query import fields, simple
from .terms import Number, require


class InvalidBucket(ValueError):
    """A documented failure. Other errors are outside the model."""


# Preferred edges of the 0..99, five-bucket example, from the manual's
# granularity table. Membership and output are calculated independently.
PREFERRED = {"R20": (0, 20, 40, 63, 90, 100),
             "E24": (0, 20, 43, 68, 91, 100),
             "1-2-5": (0, 20, 50, 100),
             "POWERSOF2": (0, 32, 64, 128)}


def category(x):
    require(type(x) is str or type(x) in NUMBERS and isfinite(x), "finite number or simple string")
    return str if type(x) is str else int


def fixed(keyed, spec):
    edges = spec["boundaries"]
    require(type(edges) is list, "literal bucket boundaries")
    kinds = {category(x) for x in edges}
    if len(edges) < 2 or len(kinds) != 1 or any(x >= y for x, y in zip(edges, edges[1:])):
        raise InvalidBucket("bucket.boundaries")
    kind, = kinds
    fallback = spec.get("default", MISSING)
    if fallback is not MISSING and category(fallback) == kind and edges[0] <= fallback < edges[-1]:
        raise InvalidBucket("bucket.default_range")
    parts = {}
    for key, row in keyed:
        lower = fallback
        if key is not MISSING and key is not None and category(key) == kind and edges[0] <= key < edges[-1]:
            lower = next(a for a, b in zip(edges, edges[1:]) if a <= key < b)
        if lower is MISSING:
            raise InvalidBucket("bucket.unmatched")
        parts.setdefault(lower, []).append(row)
    return list(parts.items())


def automatic(keyed, spec, rules):
    n = spec["buckets"]
    require(type(n) is int and -(2**31) <= n < 2**31, "int32 bucket count")
    if n < 1:
        raise InvalidBucket("bucket.positive")
    preferred = spec.get("granularity")
    keys = [key for key, _ in keyed]
    if "granularity" in spec:
        require(type(preferred) is str and preferred in PREFERRED, "unmodeled granularity")
        require(all(type(k) is str or type(k) in NUMBERS for k in keys), "non-scalar granularity case")
        if any(type(k) is str for k in keys):
            raise InvalidBucket("bucket.numeric")
        require(n == 5 and all(type(k) is int for k in keys) and sorted(keys) == list(range(100)),
                "documented granularity data set required")
        rules.add("bucket.preferred")
        edges = PREFERRED[preferred]
    else:
        if not keys:
            return []
        require(all(type(k) is int for k in keys), "automatic integer partition")
        keys.sort()
        if len(set(keys)) == 1:
            edges = (keys[0], keys[-1])
        else:
            n = min(n, len(keys))
            require(len(keys) % n == 0, "uneven automatic partition")
            width = len(keys) // n
            require(all(keys[i - 1] < keys[i] for i in range(width, len(keys), width)),
                    "automatic boundary would divide equal values")
            edges = (*keys[::width], keys[-1])
    result = []
    for i, (lower, upper) in enumerate(zip(edges, edges[1:])):
        final = i == len(edges) - 2
        members = [row for key, row in keyed if lower <= key and (key < upper or final and key == upper)]
        require(members, "empty automatic bucket")
        result.append(({"min": Number(lower), "max": Number(upper)}, members))
    require(sum(len(rows) for _, rows in result) == len(keyed), "automatic partition lost rows")
    return result


def separate(name, rows, spec, ordered, rules, scope):
    auto = name == "$bucketAuto"
    require(auto or name == "$bucket", "bucket stage")
    fields(spec, ["groupBy", "buckets" if auto else "boundaries"],
           ["output", "granularity" if auto else "default"])
    keyed = [(value(spec["groupBy"], row, rules, scope), row) for row in rows]
    if auto:
        parts = automatic(keyed, spec, rules)
    else:
        parts = fixed(keyed, spec)
    output = spec.get("output", {"count": {"$sum": 1}})
    require(type(output) is dict and output and "_id" not in output, "nonempty accumulator list")
    result = []
    for key, members in parts:
        item = {"_id": key}
        for field, acc in output.items():
            item[simple(field)] = fold(members, acc, ordered and not auto, rules, scope)
        result.append(item)
    return result
