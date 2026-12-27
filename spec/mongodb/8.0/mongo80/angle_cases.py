"""Angles, signed infinities, missing arguments and domain errors."""

from math import inf, nan

from .aggregate_cases import run
from .angles import OPS
from .array_cases import project
from .client import Client
from .conversion_cases import docs
from .terms import Long


def apply(x, operator):
    return {operator: [x, 1] if operator == "$atan2" else x}


def uniform(x):
    return project(**{name[1:]: apply(x, name) for name in OPS})


def anchor():
    return project(**{name[1:]: apply(1 if name in ("$acos", "$acosh") else "$v", name) for name in OPS})


def approximation():
    fields = {}
    for name in OPS:
        arg = {"$atan2": ["$v", -2], "$acosh": {"$add": ["$v", 2]}}.get(name, "$v")
        fields[name[1:]] = {"$round": [{name: arg}, 4]}
    return project(**fields)


def endpoints():
    return project(inverse={"$atanh": "$v"}, sine={"$round": [{"$asin": "$v"}, 5]},
                   cosine={"$round": [{"$acos": "$v"}, 5]})


def degrees():
    return project(angle={"$round": [{"$degreesToRadians": "$v"}, 5]})


def infinite(sign):
    names = ("$cosh", "$sinh", "$tanh", "$asinh", "$degreesToRadians", "$radiansToDegrees")
    return project(**{name[1:]: {name: sign * inf} for name in names}, inverse={"$acosh": inf})


def values():
    return docs(-0.75, -0.5, 0.25, 0.5, 0.75)


def histories():
    yield run("angle_anchor", docs(0, 0.0, Long(0)), [anchor()])
    yield run("angle_rounded", values(), [approximation()])
    yield run("angle_endpoints", docs(-1, 1), [endpoints()])
    yield run("angle_degrees", docs(-360, -90, 30, 45, Long(180)), [degrees()])
    yield run("angle_missing", [{"_id": 1}, {"_id": 2, "v": None}], [uniform("$v")])
    yield run("angle_special", docs(1), [uniform(nan), infinite(1), infinite(-1),
              project(y={"$atan2": [None, nan]}, x={"$atan2": [nan, None]}, other={"$atan2": [1, nan]})])
    yield run("angle_bad_type", docs("a"), [project(x=apply("$v", name)) for name in OPS])
    yield run("angle_outside", docs(1), [project(x={name: x}) for name in ("$asin", "$acos", "$atanh")
              for x in (-1.25, 1.2)] + [project(x={"$acosh": 0})])
    yield run("angle_infinite", docs(1), [project(x={name: x}) for x in (-inf, inf)
              for name in ("$sin", "$cos", "$tan")])


def clients():
    for name, records, stages in (("angle_rounded", values(), approximation()),
                                   ("angle_origin", docs(Long(0), 0.0, 0), anchor()),
                                   ("angle_edges", docs(1, -1), endpoints())):
        c = Client(name)
        c.insert(records, many=True)
        c.aggregate(stages, batchSize=3 if name == "angle_edges" else 2)
        yield c.finish()
