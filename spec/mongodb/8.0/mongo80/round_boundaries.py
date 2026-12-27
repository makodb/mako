"""Separate BSON result width from the rounding rule at negative places."""

from dataclasses import replace

from . import arithmetic, stable_client
from .aggregate_cases import compared_projection, published, run
from .array_cases import project
from .decimal128 import parse
from .terms import Long, require, same_pattern


PREFIX = "round_boundary_"
WIDTHS = {"int": (int, 9), "long": (Long, 18), "double": (float, 15), "decimal": (lambda v: parse(str(v)), 18)}


def boundary(sign):
    """Use a widened copy of each integer for the numerical nearest result."""
    rows = []
    for place in range(-1, -11, -1):
        for magnitude in range(2147483644, 2147483648 + int(sign < 0)):
            x = sign * magnitude
            rows.append({"_id": len(rows), "x": x, "wide": Long(x), "p": place})
    stages = project(source={"$type": "$x"}, rounded={"$type": {"$round": ["$x", "$p"]}},
                     cut={"$trunc": ["$x", "$p"]}, reference={"$round": ["$wide", "$p"]})
    return rows, stages


def leading(sign, kind):
    """Only inputs whose next higher decade is representable in the same type."""
    convert, limit = WIDTHS[kind]
    rows = []
    for k in range(1, limit + 1):
        middle = 5 * 10 ** (k - 1)
        for n in (middle - 1, middle, middle + 1, 10 ** k - 1):
            rows.append({"_id": len(rows), "x": convert(sign * n), "p": -k, "past": -k - 1})
    stages = project(source={"$type": "$x"}, rounded={"$round": ["$x", "$p"]},
                     cut={"$trunc": ["$x", "$p"]}, past={"$round": ["$x", "$past"]})
    return rows, stages


def cases():
    for sign in (1, -1):
        label = "upper" if sign == 1 else "lower"
        yield "width", label, boundary(sign)
        for kind in WIDTHS:
            yield "leading", label + "_" + kind, leading(sign, kind)


def alternatives(family, primary):
    rows = []
    for row in primary:
        if family == "width":
            require(row["source"] == "int" and type(row["reference"]) is Long and type(row["cut"]) is int,
                    "int32, int64 controls")
            promoted = not -(2**31) <= row["reference"] < 2**31
            require(row["rounded"] == ("long" if promoted else "int"), "release width prediction")
            rows.append({**row, "rounded": row["source"]})
        else:
            require(family == "leading" and row["source"] in WIDTHS, "numeric source")
            require(all(arithmetic.decimal(row[k]).is_zero() for k in ("cut", "past")), "zero controls")
            # Preserve sign, BSON type and (for decimals) quantum at
            # the same place. A subsequent place has a different scale.
            rows.append({**row, "rounded": row["cut"]})
    require(not same_pattern(primary, rows), "distinguishable rounding predicates")
    return rows


def trial(family, label, data, *, driver):
    name = PREFIX + family + "_" + label
    rows, stages = data
    h = run(name, rows, [stages])
    insert, q, read = h.steps
    primary = q.expect.fields["cursor"].fields["firstBatch"]
    other = alternatives(family, primary)
    if driver:
        return compared_projection(name, rows, stages, other, "client.round_" + family, "client.manual_" + family)
    q = replace(q, rules=(*q.rules, "places.round_" + family))
    return published(replace(h, steps=(insert, q, read)), "places.manual_" + family, other)


def histories():
    for args in cases():
        yield trial(*args, driver=False)


def clients():
    for args in cases():
        yield trial(*args, driver=True)


def independent(plan, index):
    if index != 2:
        return False
    driver = plan.name.startswith("driver-")
    for family, label, data in cases():
        name = ("driver-" if driver else "aggregate-") + PREFIX + family + "_" + label
        if plan.name == name:
            candidate = trial(family, label, data, driver=driver)
            if driver:
                candidate = next(stable_client.ordinary([candidate]))
            return same_pattern(plan, candidate)
    return False
