"""Single-batch nondeterministic choices over distinct, known input IDs."""

from math import isfinite

from .expressions import ExpressionFailure
from .query import fields
from .terms import Long, Sample, require


def choose(name, arg, rows, rules):
    if name == "$sample":
        if type(arg) is not dict:
            raise ExpressionFailure("sample.shape", 28745)
        if set(arg) - {"size"}:
            raise ExpressionFailure("sample.shape", 28748)
        if "size" not in arg:
            raise ExpressionFailure("sample.shape", 28749)
        n = arg["size"]
        if type(n) in (str, bool) or n is None:
            raise ExpressionFailure("sample.shape", 28746)
        if type(n) is float and isfinite(n) and n > 0 and not n.is_integer():
            raise ExpressionFailure("sample.fraction")
        require(type(n) in (int, Long) or type(n) is float and n.is_integer(), "integer sample size")
        if n < 0:
            raise ExpressionFailure("sample.invalid_size", 28747)
        if n == 0:
            rules.add("sample.empty")
        else:
            rules.add("stage.sample")
        population = rows.population if type(rows) is Sample else rows
        if type(rows) is Sample:
            require(rows.count is not None, "fixed first draw size")
            rules.add("sample.repeat")
        available = rows.count if type(rows) is Sample else len(rows)
        if n > available:
            rules.add("sample.oversize")
        return Sample(population, min(int(n), available))
    fields(arg, ["$sampleRate"])
    rate = arg["$sampleRate"]
    require(type(rate) is float and isfinite(rate), "finite sample rate")
    if not 0 <= rate <= 1:
        raise ExpressionFailure("sample.invalid_rate")
    rules.update(("stage.match", "sample.rate"))
    return Sample(rows, 0 if rate == 0 else len(rows) if rate == 1 else None)
