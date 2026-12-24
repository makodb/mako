"""Finite interval partitions for explicit and automatic aggregation buckets."""

from math import isfinite

from .accumulators import fold
from .bson_types import comparison_key
from .expressions import MISSING, value
from .predicate import NUMBERS
from .query import fields, simple
from .sort_keys import row_key
from .terms import Decimal128, Number, require, same_pattern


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


def partition(keyed, n, rules, *, array_sort=False):
    """Determine cuts by value, then restore stream order within each part."""
    if not keyed:
        return []
    ranked = []
    for i, (key, _) in enumerate(keyed):
        if key is MISSING:
            rules.add("bucket.absent")
            key = None
        if type(key) is Decimal128:
            rules.add("bucket.prices")
        if type(key) is list:
            rules.add("bucket.arrays")
        if type(key) is dict:
            rules.add("bucket.documents")
        rank = row_key({"v": key}, [("v",)], (1,))[0] if array_sort else comparison_key(key)
        ranked.append((rank, i, key))
    ranked.sort(key=lambda item: item[0])
    for (left, _, first), (right, _, second) in zip(ranked, ranked[1:]):
        if left == right:
            require(same_pattern(first, second), "ambiguous representation at an automatic boundary")
        elif left[0] != right[0]:
            rules.add("bucket.type_order")

    # Round the *initial* ratio to a nearest integer, ties up. Keep that
    # width even when a tied run takes more than its requested share.
    size = len(ranked)
    width = max(1, (2 * size + n) // (2 * n))
    if size % n:
        rules.add("bucket.width")
    result = []
    start = 0
    while start < size:
        end = size if len(result) + 1 == n else min(start + width, size)
        while end < size and ranked[end - 1][0] == ranked[end][0]:
            rules.add("bucket.equal_run")
            end += 1
        upper = ranked[min(end, size - 1)][2]
        lower = ranked[start][2]
        indices = sorted(i for _, i, _ in ranked[start:end])
        result.append(({"min": lower, "max": upper}, [keyed[i][1] for i in indices]))
        start = end
    return result


def automatic(keyed, spec, rules):
    n = spec["buckets"]
    require(type(n) is int and -(2**31) <= n < 2**31, "int32 bucket count")
    if n < 1:
        raise InvalidBucket("bucket.positive")
    if "granularity" not in spec:
        return partition(keyed, n, rules)
    preferred = spec["granularity"]
    keys = [key for key, _ in keyed]
    require(type(preferred) is str and preferred in PREFERRED, "unmodeled granularity")
    require(all(type(k) is str or type(k) in NUMBERS for k in keys), "non-scalar granularity case")
    if any(type(k) is str for k in keys):
        raise InvalidBucket("bucket.numeric")
    require(n == 5 and all(type(k) is int for k in keys) and sorted(keys) == list(range(100)),
            "documented granularity data set required")
    rules.add("bucket.preferred")
    edges = PREFERRED[preferred]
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
            if auto and type(acc) is dict and len(acc) == 1:
                op = next(iter(acc))
                if op in ("$first", "$last", "$firstN", "$lastN", "$push", "$mergeObjects"):
                    rules.add("bucket.input_order")
            item[simple(field)] = fold(members, acc, ordered, rules, scope, automatic=auto)
        result.append(item)
    return result
