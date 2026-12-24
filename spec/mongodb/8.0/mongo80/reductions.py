"""Exact statistics for expression lists, arrays, groups and windows."""

from math import isfinite, isqrt

from . import arithmetic, numeric_order
from .bson_types import NUMBERS, comparison_key
from .terms import Decimal128, Long, require, same_pattern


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


def reduce_values(name, values):
    from .expressions import MISSING

    if name in ("$min", "$max"):
        present = [x for x in values if x is not MISSING and x is not None]
        if not present:
            return None
        pick = (min if name == "$min" else max)(present, key=comparison_key)
        require(all(comparison_key(x) != comparison_key(pick) or same_pattern(x, pick)
                    for x in present), "unambiguous extremum representation")
        return pick
    numbers = [x for x in values if type(x) in numeric_order.TYPES]
    if name in DEVIATIONS:
        require(all(type(x) in NUMBERS for x in numbers), "nondecimal standard deviation")
        return deviation(numbers, name == "$stdDevSamp")
    require(name in ("$sum", "$avg"), "numeric fold")
    if any(type(x) is Decimal128 for x in numbers):
        return arithmetic.decimal_fold(numbers, average=name == "$avg")
    result = total(numbers)
    if name == "$sum":
        return result
    if not numbers:
        return None
    mean = float(result) / len(numbers)
    if all(type(x) in (int, Long) for x in numbers):
        require(sum(numbers) / len(numbers) == mean, "unambiguous integral mean")
    return mean


def expression(name, arg, evaluate):
    if type(arg) is list:
        require(len(arg) >= 2, "distinct expression list operands")
        operands = [evaluate(item) for item in arg]
    else:
        operands = evaluate(arg)
        require(type(operands) is list, "single array operand")
    return reduce_values(name, operands)


def total(numbers):
    # An exact binary subtotal or two like-signed, overflowing doubles.
    if any(type(x) is float for x in numbers):
        if len(numbers) == 2 and all(type(x) is float and isfinite(x) for x in numbers):
            result = numbers[0] + numbers[1]
            if not isfinite(result):
                return result
        if len(numbers) == 1 and type(numbers[0]) is float:
            return numbers[0]
        require(all(isfinite(x) for x in numbers), "finite binary inputs")
        ratios = [x.as_integer_ratio() for x in numbers]
        scale = max(d for _, d in ratios)
        aligned = [n * (scale // d) for n, d in ratios]
        require(sum(map(abs, aligned)).bit_length() <= 53, "every partial sum exactly representable")
        return sum(aligned) / scale
    pos = sum(x for x in numbers if x > 0)
    neg = sum(x for x in numbers if x < 0)
    if pos >= 2**63 or neg < -(2**63):
        require(not pos or not neg, "cancellation after int64 overflow")
        return float(pos + neg)
    if any(type(x) is Long for x in numbers):
        return Long(pos + neg)
    if pos >= 2**31 or neg < -(2**31):
        require(not pos or not neg, "cancellation after overflow")
        return Long(pos + neg)
    return pos + neg
