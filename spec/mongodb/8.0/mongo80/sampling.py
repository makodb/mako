"""Single-batch nondeterministic choices over distinct, known input IDs."""

from math import isfinite

from .expressions import ExpressionFailure
from .query import fields
from .terms import Sample, require


def choose(name, arg, rows, rules):
    if name == "$sample":
        fields(arg, ["size"])
        n = arg["size"]
        if type(n) is float and isfinite(n) and n > 0 and not n.is_integer():
            raise ExpressionFailure("sample.fraction")
        require(type(n) is int, "integer sample size")
        if n == 0:
            raise ExpressionFailure("sample.zero")
        if n < 0:
            raise ExpressionFailure("sample.invalid_size")
        require(n <= len(rows) <= 100, "random sort selection from a small population")
        rules.add("stage.sample")
        return Sample(rows, n)
    fields(arg, ["$sampleRate"])
    rate = arg["$sampleRate"]
    require(type(rate) is float and isfinite(rate), "finite sample rate")
    if not 0 <= rate <= 1:
        raise ExpressionFailure("sample.invalid_rate")
    rules.update(("stage.match", "sample.rate"))
    return Sample(rows, 0 if rate == 0 else len(rows) if rate == 1 else None)
