"""Exact statistics for expression lists, arrays, groups and windows."""

from math import isfinite, isqrt

from .predicate import NUMBERS
from .terms import Decimal128, Long, Millis, ObjectId, Timestamp, require


DEVIATIONS = {"$stdDevPop", "$stdDevSamp"}
REDUCTIONS = DEVIATIONS | {"$min", "$max", "$sum", "$avg"}


def deviation(numbers, sample):
    n = len(numbers)
    if n <= int(sample):
        return None
    # Twice each value is integral. Use the centered sum of squares
    # identity and require an exactly representable final square root.
    require(all(abs(x) < 2**45 and (2 * x) % 1 == 0 for x in numbers), "bounded half-integers")
    scaled = [int(2 * x) for x in numbers]
    numerator = n * sum(x * x for x in scaled) - sum(scaled) ** 2
    denominator = 4 * n * (n - int(sample))
    root = isqrt(numerator * denominator)
    require(root * root == numerator * denominator, "rational standard deviation")
    result = root / denominator
    a, b = result.as_integer_ratio()
    require(a * denominator == b * root, "exact double standard deviation")
    return result


def comparison_key(v):
    if type(v) in NUMBERS:
        require(isfinite(v), "finite order")
        return 0, v
    if type(v) is str:
        return 1, v.encode("utf-8")
    if type(v) is list:
        require(all(type(x) is int for x in v), "arrays of int32")
        return 2, tuple(v)
    if type(v) is ObjectId:
        return 3, v.data
    if type(v) is bool:
        return 4, v
    if type(v) is Millis:
        return 5, v.value
    require(type(v) is Timestamp, "covered comparison types")
    return 6, v.value


def reduce_values(name, values):
    from .expressions import MISSING

    if name in ("$min", "$max"):
        present = [x for x in values if x is not MISSING and x is not None]
        if not present:
            return None
        pick = (min if name == "$min" else max)(present, key=comparison_key)
        require(all(type(x) is type(pick) or comparison_key(x) != comparison_key(pick)
                    for x in present), "no ties between different numeric widths")
        return pick
    require(all(type(x) is not Decimal128 for x in values), "decimal reductions require separate precision rules")
    numbers = [x for x in values if type(x) in NUMBERS]
    if name in DEVIATIONS:
        return deviation(numbers, name == "$stdDevSamp")
    result = total(numbers)
    if name == "$sum":
        return result
    require(name == "$avg" and abs(result) < 2**52, "bounded average")
    return result / len(numbers) if numbers else None


def expression(name, arg, evaluate):
    if type(arg) is list:
        require(len(arg) >= 2, "distinct expression list operands")
        operands = [evaluate(item) for item in arg]
    else:
        operands = evaluate(arg)
        require(type(operands) is list, "single array operand")
    return reduce_values(name, operands)


def total(numbers):
    # Avoid reduction-order ambiguity. No cancellation across an overflow
    # boundary and no inexact binary addition in the selected histories.
    if any(type(x) is float for x in numbers):
        require(all(float(x * 2).is_integer() for x in numbers)
                and sum(abs(x) for x in numbers) < 2**51, "exact half-integer sums")
        return float(sum(numbers))
    pos = sum(x for x in numbers if x > 0)
    neg = sum(x for x in numbers if x < 0)
    require(pos < 2**63 and neg >= -(2**63), "int64 overflow")
    if any(type(x) is Long for x in numbers):
        return Long(pos + neg)
    if pos >= 2**31 or neg < -(2**31):
        require(not pos or not neg, "cancellation after overflow")
        return Long(pos + neg)
    return pos + neg
