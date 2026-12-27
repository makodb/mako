"""One BSON tag per literal and explicit zero and one at each numeric width."""

from dataclasses import replace

from . import declared_any, declared_booleans as boolean, legacy_fields as legacy
from .decimal128 import parse
from .operator_trials import WIRE, failure
from .option_pairs import monitored
from .terms import Long, Step


SUITE = "boolean-arguments"
PREFIX = "argument_bool_"


def rejected():
    for tag, value in declared_any.values():
        if tag != "bool":
            yield value
    for literal in (0, 1):
        yield from (literal, Long(literal), float(literal), parse(str(literal)))


def history(command, field, side):
    plan = legacy.read(command, field, False, "tags_" + side)
    seed, valid = plan.steps
    rejected_steps = tuple(Step((*WIRE, "declaration.boolean_tags"),
                                {**valid.request, field: value}, failure(None), invalid_type=field)
                           for value in rejected())
    valid = replace(valid, rules=(*WIRE, "declaration.boolean_result"))
    controls = [valid]
    if field == "allowDiskUse":
        controls.append(replace(valid, request={**valid.request, field: True}))
    plain = legacy.Case(plan.name.removeprefix("legacy_"))
    plain.check([legacy.ONE, legacy.TWO])
    return replace(plan, name=PREFIX + command + "_" + field,
                   steps=(seed, *rejected_steps, *controls, *plain.steps))


def independent(plan, index):
    return index > 1


def histories(*, driver):
    for command, keys in (("find", boolean.FIND), ("aggregate", ("allowDiskUse",))):
        for key in keys:
            plan = history(command, key, "c" if driver else "w")
            yield monitored(plan, "client.boolean_tags") if driver else plan
