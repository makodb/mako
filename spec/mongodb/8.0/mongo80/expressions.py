"""Pure aggregation expressions. An absent path is distinct from BSON null."""

from enum import Enum

from .query import simple
from .terms import Bag, Long, require


class Missing(Enum):
    VALUE = 1


MISSING = Missing.VALUE


def value(expr, row, rules):
    if type(expr) is str and expr.startswith("$"):
        rules.add("expr.path")
        current = row
        for part in expr[1:].split("."):
            simple(part)
            require(type(current) is not list, "field paths through arrays")
            if type(current) is not dict or part not in current:
                return MISSING
            current = current[part]
        require(type(current) is not Bag, "downstream use of unordered arrays")
        return current
    require(expr is None or type(expr) in (int, str, bool, Long, float), "literal or field path")
    return expr
