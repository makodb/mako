"""Computed find projections for the release's numeric remainder cases."""

from dataclasses import replace

from . import operator_trials
from .client import Call, ClientHistory
from .model import Model
from .numeric_order_cases import DOUBLE_NAN
from .terms import Contains, Long, require


ZERO = "find.mod_zero"
VALUE = "find.mod_projection"
CLIENT = "client.find_mod"
PREFIX = "project_mod_"


def operands():
    # Each of the three ordinary numeric types occurs in both positions.
    # Include both integer-valued and fractional doubles and wide integers.
    for right in (3.0, Long(3), 3):
        yield 138.5, right
    for left in (8, Long(8)):
        for right in (3.25, 3.0, 3, Long(3)):
            yield left, right
    yield Long(500_000_000_000), 450_000_000_000.0
    yield Long(800_000_000_000), Long(300_000_000_000)


def scenarios(label):
    if label == "finite":
        rows = [{"_id": i, "key": i, "v": x, "m": y} for i, (x, y) in enumerate(operands())]
        return rows, [({}, {"key": 1, "value": {"$mod": ["$v", "$m"]}, "_id": 0})]
    if label == "special":
        inputs = (DOUBLE_NAN, float("inf"), -float("inf"))
        pairs = [*([x, "$v"] for x in inputs), *(["$v", y] for y in inputs)]
        return [{"_id": 1, "v": 10.0}], [({}, {"value": {"$mod": pair}, "_id": 0}) for pair in pairs]
    require(label == "zero", "published find projection family")
    rows = [{"_id": i, "v": typ(10)} for i, typ in enumerate((float, int, Long))]
    return rows, [({"_id": r["_id"]}, {"key": 1, "value": {"$mod": ["$v", type(r["v"])(0)]}, "_id": 0})
                  for r in rows]


def plan(label, *, client=False):
    rows, cases = scenarios(label)
    name = PREFIX + label
    model = Model(name, "examples", ("c_" if client else "wire_") + name)
    model.issue({"insert": model.collection, "documents": rows})
    read = {"find": model.collection, "sort": {"_id": 1}}
    for selector, projection in cases:
        model.issue({**read, "filter": selector, "projection": projection})
        current = model.steps[-1]
        if label == "zero":
            require(ZERO in current.rules, "zero divisor outside a lazy branch")
        else:
            model.steps[-1] = replace(current, rules=(*current.rules, VALUE))
    model.issue(read)
    return model.finish()


def histories():
    for label in ("finite", "special", "zero"):
        yield plan(label)


def clients():
    for label in ("finite", "special", "zero"):
        h = plan(label, client=True)
        calls = []
        for index, s in enumerate(h.steps):
            req, started = operator_trials.simple_command(s, h.profile)
            if ZERO in s.rules:
                codes = tuple(option.fields["code"].value for option in s.expect.choices)
                expected = operator_trials.server_failure(operator_trials.failure(codes), started,
                                                          binding="zero" + str(index))
            else:
                expected = Contains({"events": [started], "success": True, "reply": s.expect}, ("error",))
            calls.append(Call(("client.monitor", CLIENT), s.command, req, expected))
        yield ClientHistory("driver-" + h.name, tuple(calls))
