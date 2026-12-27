"""Numeric order for queries and expressions, independent of arithmetic conversions."""

from decimal import Decimal

from .decimal128 import render
from .terms import Decimal128, Long, require


TYPES = (int, Long, float, Decimal128)


def key(value):
    """Represent every finite double exactly, even beyond 34 decimal digits."""
    if type(value) in (int, Long):
        return 1, int(value)
    require(type(value) in (float, Decimal128), "numeric comparison")
    # Neither constructor performs a context-rounded arithmetic operation.
    exact = Decimal.from_float(value) if type(value) is float else Decimal(render(value))
    if exact.is_nan():
        return 0, 0
    return 1, exact


def bounds(name, value, operand):
    """Query comparisons isolate NaN. Expression and sort comparisons use the total order."""
    require(name in ("$lt", "$lte", "$gt", "$gte"), "query inequality")
    a, b = key(value), key(operand)
    if a[0] == 0 or b[0] == 0:
        return a[0] == b[0] and name in ("$gte", "$lte")
    if name == "$lt":
        return a < b
    if name == "$gt":
        return a > b
    return a <= b if name == "$lte" else a >= b
