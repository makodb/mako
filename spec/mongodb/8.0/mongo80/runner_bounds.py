"""Numeric unified match operators on documents returned via the C driver."""

from dataclasses import replace

from . import stable_client
from .client import Client
from .terms import Long, NumericBound, require


LOWER = "client.runner_lower"
UPPER = "client.runner_upper"
EDGE = 2**53
LIMITS = {"int": 1, "long": Long(1), "double": 1.0,
          "large": Long(EDGE + 1), "negative": Long(-EDGE - 1)}


def criterion(document):
    require(type(document) is dict and len(document) == 1, "one unified bound")
    (operator, expected), = document.items()
    return NumericBound(operator, expected)


def history(operator, label):
    require(operator in ("$$lte", "$$gte") and label in LIMITS, "registered unified comparison")
    upper = operator == "$$lte"
    limit = LIMITS[label]
    bound = criterion({operator: limit})
    if label in ("large", "negative"):
        offset = -1 if upper else 1
        values = [limit, Long(limit + offset), float(limit + offset)]
    else:
        values = [1, Long(1), 1.0, *([0, Long(-1), -0.0] if upper else [2, Long(3), 1.1])]
    c = Client("limits_" + operator[2:] + "_" + label)
    c.insert([{"_id": i, "v": value} for i, value in enumerate(values)], many=True)
    # First verify every BSON width and stored value. Then apply only the
    # runner's inclusive predicate to the same result, with the same sort.
    c.find({}, sort={"_id": 1})
    c.find({}, sort={"_id": 1})
    read = c.calls[-1]
    rows = [{"_id": i, "v": bound} for i in range(len(values))]
    expected = replace(read.expect, fields={**read.expect.fields, "rows": rows})
    c.calls[-1] = replace(read, rules=(*read.rules, UPPER if upper else LOWER), expect=expected)
    return next(stable_client.ordinary([c.finish()]))


def histories():
    return [history(operator, label) for operator in ("$$lte", "$$gte") for label in LIMITS]
