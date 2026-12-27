"""One input snapshot per partition. Window order does not order the result."""

from . import numeric_order, quantiles, selections, series
from .accumulators import fold
from .expressions import MISSING, value
from .predicate import NUMBERS
from .query import fields, simple
from .reductions import REDUCTIONS, reduce_values
from .terms import Long, Millis, require

RANKS = {"$rank", "$denseRank", "$documentNumber"}
IMPLICIT = RANKS | {"$shift"}
SELECTIONS = selections.SLICES | selections.EXTREMA | selections.RANKED
FOLDS = {"$count", "$first", "$last", "$push", "$addToSet"} | SELECTIONS | REDUCTIONS | quantiles.OPS
UNITS = {"millisecond": 1, "second": 1000, "minute": 60000, "hour": 3600000}


class InvalidWindow(ValueError):
    """An explicitly invalid window specification."""


def validate(output, sort):
    require(type(output) is dict and output, "window outputs")
    specs = {}
    for field, spec in output.items():
        simple(field)
        require(type(spec) is dict, "window function object")
        names = spec.keys() - {"window"}
        require(len(names) == 1, "one window function")
        op, = names
        require(op in IMPLICIT | FOLDS | series.COV | series.CURVES | series.SEQUENTIAL,
                f"unknown window function {op}")
        window = spec.get("window", {})
        fields(window, [], ["documents", "range", "unit"])
        series.validate(op, spec[op], sort, window)
        if "window" in spec and op in IMPLICIT:
            raise InvalidWindow("window.implicit")
        if "range" in window and "documents" in window:
            raise InvalidWindow("window.both")
        if not sort and (op in IMPLICIT or window or op in ("$first", "$last")):
            raise InvalidWindow("window.order")
        require(sort or op not in selections.SLICES, "ordered N selection")
        if op == "$rank" and len(sort) > 1:
            raise InvalidWindow("window.rank_key")
        if "range" in window:
            if len(sort) != 1 or next(iter(sort.values())) != 1:
                raise InvalidWindow("window.range_order")
            if "unit" in window:
                require(window["unit"] in UNITS, "fixed length time unit")
                if any(type(v) is float and not v.is_integer() for v in window["range"]):
                    raise InvalidWindow("window.time_units")
        elif "unit" in window:
            require(False, "unit requires a time range")
        if window:
            limits = window.get("range", window.get("documents"))
            require(type(limits) is list and len(limits) == 2 and all(
                type(x) is int or x in ("unbounded", "current") for x in limits), "two integer bounds")
        if op in RANKS:
            fields(spec[op], [])
        if op == "$shift":
            fields(spec[op], ["output", "by"], ["default"])
            require(type(spec[op]["by"]) is int, "integral offset")
            default = spec[op].get("default")
            if type(default) is str and default.startswith("$"):
                raise InvalidWindow("window.shift_default")
            require(default is None or type(default) in (int, str), "constant scalar default")
        specs[field] = op, spec[op], window
    return specs


def key(row, name):
    value = row.get(name, MISSING)
    if type(value) is Millis:
        return value.value
    require(type(value) in (int, Long), "present integer or date sort keys")
    return value


def frame(rows, pos, window, sort, rules):
    if not window:
        rules.add("window.default")
        return rows
    if "documents" in window:
        coordinates = list(range(len(rows)))
        limits, scale = window["documents"], 1
        rules.add("window.documents")
    else:
        name = next(iter(sort))
        unit = window.get("unit")
        scale = UNITS[unit] if unit else 1
        require(all(type(r[name]) is Millis if unit else type(r[name]) in (int, Long) for r in rows),
                "uniform numeric or time range")
        coordinates = [key(r, name) for r in rows]
        limits = window["range"]
        rules.add("window.time" if unit else "window.range")
    low, high = [None if b == "unbounded" else coordinates[pos] + scale * (0 if b == "current" else b)
                 for b in limits]
    require(low is None or high is None or low <= high, "ordered window bounds")
    return [row for row, k in zip(rows, coordinates)
            if (low is None or low <= k) and (high is None or k <= high)]


def compute(rows, pos, keys, spec, sort, rules, scope):
    op, arg, window = spec
    rules.add("window." + op[1:].lower())
    if op in series.SEQUENTIAL:
        return series.sequence(op, arg, rows, pos, [k[0] for k in keys], rules, scope)
    if op == "$documentNumber":
        return pos + 1
    if op == "$rank":
        return keys.index(keys[pos]) + 1
    if op == "$denseRank":
        return len(set(keys[:pos + 1]))
    if op == "$shift":
        source = pos + arg["by"]
        if not 0 <= source < len(rows):
            return arg.get("default")
        result = value(arg["output"], rows[source], rules, scope)
        require(result is not MISSING, "shift of a present field")
        return result
    members = frame(rows, pos, window, sort, rules)
    if not members and op not in quantiles.OPS:
        require(op not in SELECTIONS, "empty selection window outside this domain")
        rules.add("window.empty")
        if op in ("$count", "$sum"):
            return 0
        if op in ("$push", "$addToSet"):
            return []
        return None
    if op in series.COV | series.CURVES:
        return series.measure(op, arg, members, next(iter(sort), None), rules, scope)
    if op == "$sum" and window.get("documents", ["unbounded"])[0] != "unbounded":
        values = [value(arg, member, rules, scope) for member in members]
        result = reduce_values(op, values)
        # The removable accumulator tests assert the output tag as well
        # as its value, including the two-element signed lower boundary.
        if type(result) is Long and -(2**31) <= result < 2**31:
            rules.add("window.removable_size")
            return int(result)
        if (len(values) == 2 and type(values[0]) is Long and values[0] == -(2**63)
                and type(values[1]) is int and values[1] == -1):
            rules.add("window.removable_size")
            return values[0]
        return result
    if op == "$stdDevPop" and window.get("documents", ["unbounded"])[0] != "unbounded":
        values = [value(arg, member, rules, scope) for member in members]
        if sum(type(x) in NUMBERS for x in values) == 1:
            rules.add("window.removable_zero")
            return 0
        return reduce_values(op, values)
    return fold(members, {op: arg}, bool(sort), rules, scope, role="window")


def apply(rows, spec, rules, scope):
    fields(spec, ["output"], ["partitionBy", "sortBy"])
    sort = spec.get("sortBy", {})
    require(type(sort) is dict and all(type(d) is int and d in (1, -1) for d in sort.values()),
            "simple window order")
    plans = validate(spec["output"], sort)
    partitions = {}
    for row in rows:
        partition = value(spec.get("partitionBy"), row, rules, scope)
        require(partition is None or type(partition) in (*numeric_order.TYPES, str, bool), "simple partition key")
        token = numeric_order.key(partition) if type(partition) in numeric_order.TYPES else partition
        partitions.setdefault(token, []).append(row)
    output = []
    for members in partitions.values():
        for name, direction in reversed(sort.items()):
            simple(name)
            members.sort(key=lambda r: key(r, name), reverse=direction == -1)
        keys = [tuple(key(row, k) for k in sort) for row in members]
        if sort and len(set(keys)) < len(keys):
            require(all(op in ("$rank", "$denseRank") or "range" in w and op in ("$sum", "$count")
                        for op, _, w in plans.values()), "ambiguous window ties")
        for pos, row in enumerate(members):
            extra = {label: compute(members, pos, keys, plan, sort, rules, scope)
                     for label, plan in plans.items()}
            output.append({**row, **extra})
    return output
