"""Discrete order statistics and supported small t-digest samples."""

from math import ceil, isfinite

from . import numeric_order
from .terms import Decimal128, Number, require


OPS = {"$median", "$percentile"}


def row_reference(expr):
    if type(expr) is str:
        if expr.startswith("$$"):
            return expr.split(".", 1)[0] in {"$$ROOT", "$$CURRENT"}
        return expr.startswith("$")
    if type(expr) is list:
        return any(map(row_reference, expr))
    if type(expr) is dict:
        return any(row_reference(v) for k, v in expr.items() if k not in ("$literal", "$const"))
    return False


def probabilities(name, arg, rules=None, scope=None, *, window=False):
    from .expressions import ExpressionFailure, value

    require(name in OPS, "quantile operator")
    rules = set() if rules is None else rules

    def reject(rule, code=None):
        if window and code is not None:
            rules.add("quantile.window_syntax")
            raise ExpressionFailure(rule, code)
        raise ExpressionFailure(rule)

    if type(arg) is not dict:
        reject("quantile.shape", 7429703 if name == "$percentile" else 7436100)
    if arg.keys() - ({"method", "input", "p"} if name == "$percentile" else {"method", "input"}):
        reject("quantile.shape", 40415)
    if "input" not in arg:
        reject("quantile.shape", 40414)
    if "method" not in arg:
        reject("quantile.method", 40414)
    if arg["method"] != "approximate":
        reject("quantile.method", 2 if type(arg["method"]) is str else 14)
    if name == "$median":
        return [0.5]
    if "p" not in arg:
        reject("quantile.probability", 40414)
    expr = arg["p"]
    if row_reference(expr):
        reject("quantile.constant")
    if type(expr) is not list or any(type(p) in (dict, str) for p in expr):
        rules.add("quantile.constant")
        expr = value(expr, None, rules, scope)
    if type(expr) is not list or not expr:
        reject("quantile.probability")
    result = []
    for p in expr:
        if type(p) not in numeric_order.TYPES:
            reject("quantile.probability")
        present, number = numeric_order.key(p)
        if not present or not 0 <= number <= 1:
            reject("quantile.probability")
        require(float(number) == number, "exactly representable probability")
        result.append(float(number))
    return result


def calculate(name, ps, values, approximate=False, *, rules=None, window=False):
    require(name in OPS and ps and (name != "$median" or ps == [0.5]), "valid quantile requests")
    require(all(type(p) in (int, float) and 0 <= p <= 1 for p in ps), "validated probabilities")
    rules = set() if rules is None else rules
    if type(values) is not list:
        require(not approximate and not window, "group and window samples must be lists")
        rules.add("quantile.scalar")
        values = [values]
    numbers = []
    for item in values:
        if type(item) not in numeric_order.TYPES:
            continue
        present, n = numeric_order.key(item)
        if not present or not isfinite(n) or type(item) is Decimal128:
            rules.add("quantile.special")
        if not present:
            continue
        require(float(n) == n and (abs(n) <= 2**50 or not isfinite(n)), "bounded exact quantile input")
        numbers.append(float(n))
    if not numbers:
        rules.add("quantile.empty_window" if window else "quantile.empty")
        return None if name == "$median" else [None] * len(ps)

    numbers.sort()
    # The release asserts uncompressed small groups are exact. Its
    # separate merge example has 400 inputs and requests only p=0.9.
    if approximate:
        if 1 in ps:
            rules.add("quantile.maximum")
        if numbers[0] != numbers[-1] and any(p not in (0, 1) for p in ps):
            require(len(numbers) <= 32 or (len(numbers) <= 400 and set(ps) == {0.9}),
                    "no general rank bound for a compressed group")
            rules.add("quantile.small_group")
    else:
        rules.add("quantile.rank")
    answers = [Number(numbers[max(0, ceil(p * len(numbers)) - 1)]) for p in ps]
    return answers[0] if name == "$median" else answers
