"""Small ordered partitions, with exact rational coordinates and observations."""

from .expressions import MISSING, value
from .predicate import NUMBERS
from .query import fields
from .terms import Decimal128, Long, Millis, Number, require


COV = {"$covariancePop", "$covarianceSamp"}
CURVES = {"$derivative", "$integral"}
FILL = {"$linearFill", "$locf"}
SEQUENTIAL = FILL | {"$expMovingAvg"}
UNITS = {"millisecond": 1, "second": 1000, "minute": 60000, "hour": 3600000,
         "day": 86400000, "week": 604800000}


def validate(op, arg, sort, window):
    from .windows import InvalidWindow

    if op in COV:
        require(type(arg) is list and len(arg) == 2, "one pair of expressions")
        return
    if op == "$linearFill" and not sort:
        raise InvalidWindow("window.order")
    if op in SEQUENTIAL | CURVES:
        require(len(sort) == 1 and next(iter(sort.values())) == 1, "one increasing coordinate")
    if op in SEQUENTIAL:
        require(not window, "partition-wide sequence")
    if op in CURVES:
        fields(arg, ["input"], ["unit"])
        if op == "$derivative" and not window:
            raise InvalidWindow("window.derivative_frame")
        require("unit" not in arg or arg["unit"] in UNITS, "fixed time unit")
    if op == "$expMovingAvg":
        fields(arg, ["input"], ["N", "alpha"])
        if ("N" in arg) == ("alpha" in arg):
            raise InvalidWindow("window.smoothing")
        if "N" in arg:
            require(type(arg["N"]) is int and arg["N"] in (3, 7), "simple binary weights")
        else:
            require(type(arg["alpha"]) is float and arg["alpha"] in (0.25, 0.5, 0.75), "simple binary weights")


def ratio(a, b):
    require(b > 0, "positive denominator")
    result = a / b
    x, y = result.as_integer_ratio()
    require(a * y == b * x, "exact ratio")
    return result


def small(n):
    require(type(n) in (int, Long) and abs(n) < 2**20, "bounded integer observations")
    return int(n)


def covariance(op, pairs):
    usable = []
    for pair in pairs:
        require(all(type(x) is not Decimal128 for x in pair), "nondecimal covariance")
        if all(type(x) in NUMBERS for x in pair):
            usable.append(tuple(small(x) for x in pair))
    n = len(usable)
    sample = op == "$covarianceSamp"
    if n <= int(sample):
        return None
    if n == 1:
        require(len(pairs) == 1, "isolated population singleton review")
        return Number(0)
    a, b = zip(*usable)
    numerator = n * sum(x * y for x, y in usable) - sum(a) * sum(b)
    return ratio(numerator, n * (n - int(sample)))


def slope(first, last, distance, scale):
    # The third published truck speed distinguishes these operations
    # from dividing by an interval already converted into hours.
    require(distance > 0 and all(type(x) in NUMBERS and abs(x) < 2**20 for x in (first, last)),
            "bounded, finite slope")
    return (last - first) / distance * scale


def measure(op, arg, rows, coordinate, rules, scope):
    from .windows import InvalidWindow

    if op in COV:
        return covariance(op, [[value(v, r, rules, scope) for v in arg] for r in rows])
    require(op in CURVES, "curve operator")
    keys = [r[coordinate] for r in rows]
    if "unit" in arg and all(type(k) in (int, Long) for k in keys):
        raise InvalidWindow("window.time_axis")
    scale = UNITS[arg["unit"]] if "unit" in arg else 1
    if "unit" in arg:
        require(all(type(k) is Millis for k in keys), "date coordinates")
        keys = [k.value for k in keys]
    else:
        keys = [small(k) for k in keys]
    if op == "$derivative":
        require(len(rows) >= 2, "two distinct endpoints")
        first, last = (value(arg["input"], r, rules, scope) for r in (rows[0], rows[-1]))
        return Number(slope(first, last, keys[-1] - keys[0], scale))
    heights = [small(value(arg["input"], r, rules, scope)) for r in rows]
    area = sum((x1 - x0) * (y0 + y1) for x0, x1, y0, y1 in zip(keys, keys[1:], heights, heights[1:]))
    return Number(ratio(area, 2 * scale))


def absent(item):
    return item is None or item is MISSING


def fill(items, pos, linear, axis):
    if not absent(items[pos]):
        return items[pos]
    left = next((i for i in range(pos - 1, -1, -1) if not absent(items[i])), None)
    if left is None:
        return None
    if not linear:
        return items[left]
    right = next((i for i in range(pos + 1, len(items)) if not absent(items[i])), None)
    if right is None:
        return None
    require(len({y - x for x, y in zip(axis, axis[1:])}) == 1, "uniform spacing")
    a, b = small(items[left]), small(items[right])
    return Number(ratio(a * (right - pos) + b * (pos - left), right - left))


def sequence(op, arg, rows, pos, axis, rules, scope):
    if op in FILL:
        items = [value(arg, row, rules, scope) for row in rows]
        return fill(items, pos, op == "$linearFill", axis)
    require(op == "$expMovingAvg" and len(rows) <= 12, "short moving average")
    shift = int(4 * arg["alpha"]) if "alpha" in arg else 8 // (arg["N"] + 1)
    numerator, denominator = None, 1
    for row in rows[:pos + 1]:
        n = value(arg["input"], row, rules, scope)
        require(type(n) is not Decimal128, "nondecimal moving average")
        if type(n) not in NUMBERS:
            continue
        if numerator is None:
            numerator = small(n)
        else:
            numerator = shift * small(n) * denominator + (4 - shift) * numerator
            denominator *= 4
    require(numerator is not None, "numeric seed")
    return Number(ratio(numerator, denominator))
