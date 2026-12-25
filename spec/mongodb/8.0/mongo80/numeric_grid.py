"""Full numeric grids with a binary64 or Decimal128 step."""

from . import arithmetic
from .expressions import ExpressionFailure
from .numeric_order import key
from .terms import Decimal128, require


def grid(rows, field, step, bounds, rules):
    """A single axis with distinct coordinates and aligned interior inputs."""
    if (type(bounds) is list and len(bounds) == 2 and all(type(v) is Decimal128 for v in bounds)
            and type(step) is float and 0 < step < float("inf")
            and all(type(row[field]) is float for row in rows)):
        raise ExpressionFailure("gaps.decimal_bounds", 5876900)
    require(bounds == "full" and type(step) in (float, Decimal128), "typed full grid")
    require(all(type(row[field]) in (float, Decimal128) for row in rows), "floating point grid")
    require(all(arithmetic.decimal(x).is_finite() for x in [step, *(row[field] for row in rows)]),
            "finite grid")
    require(arithmetic.decimal(step) > 0, "positive grid step")
    inputs = {key(row[field]): row[field] for row in rows}
    require(len(inputs) == len(rows), "distinct floating point inputs")
    rules.update(("gaps.full", "gaps.fraction"))
    result = list(rows)
    occupied = sorted(inputs)
    current = inputs[occupied[0]]
    upper = occupied[-1]
    for boundary in occupied[1:]:
        while True:
            # Repeated addition matters. At an occupied point the next
            # addition uses the supplied BSON type, even at equal value.
            candidate = arithmetic.pair("$add", current, step, set())
            position = key(candidate)
            require(arithmetic.decimal(candidate).is_finite() and position > key(current),
                    "finite advancing grid")
            if position >= boundary:
                require(position == boundary or boundary == upper, "aligned interior grid points")
                current = inputs[boundary]
                break
            require(len(result) < 1024, "bounded numeric expansion")
            result.append({field: candidate})
            current = candidate
    return result
