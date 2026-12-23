"""Exact order-statistic positions and constant distributions for approximate groups."""

from .predicate import NUMBERS
from .query import fields
from .terms import Decimal128, Number, require


OPS = {"$median", "$percentile"}


def probabilities(name, arg):
    from .expressions import ExpressionFailure

    fields(arg, ["input"], ["method", "p"] if name == "$percentile" else ["method"])
    if arg.get("method") != "approximate":
        raise ExpressionFailure("quantile.method")
    if name == "$median":
        return [0.5]
    if "p" not in arg:
        raise ExpressionFailure("quantile.probability")
    requested = arg["p"]
    require(type(requested) is list and requested, "nonempty probability list")
    for p in requested:
        require(type(p) in (*NUMBERS, str), "literal probability or invalid string")
        if type(p) is str:
            require(not p.startswith("$"), "literal probability")
            raise ExpressionFailure("quantile.probability")
        if not 0 <= p <= 1:
            raise ExpressionFailure("quantile.probability")
    return requested


def calculate(name, ps, values, approximate=False):
    require(type(values) is list and all(type(v) is not Decimal128 for v in values),
            "nondecimal quantile input")
    numbers = sorted(v for v in values if type(v) in NUMBERS)
    require(numbers and all(abs(v) <= 2**50 for v in numbers), "nonempty bounded numeric sample")
    constant = numbers[0] == numbers[-1]
    require(not approximate or constant or all(p in (0, 1) for p in ps),
            "only endpoints are exact for nonconstant t-digest inputs")
    answers = []
    for p in ps:
        top, bottom = p.as_integer_ratio()
        index, remainder = divmod(top * (len(numbers) - 1), bottom)
        # Keep only endpoints and common quartile positions for which
        # the documented examples select an actual observation.
        require(constant or (p in (0, 0.25, 0.5, 0.75, 1) and not remainder),
                "unambiguous order statistic")
        answers.append(Number(numbers[index]))
    return answers[0] if name == "$median" else answers
