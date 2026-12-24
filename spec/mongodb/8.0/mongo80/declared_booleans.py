"""The concrete OptionalBool examples in the release IDL parser tests."""

from dataclasses import replace

from . import legacy_fields as legacy, storage_statistics
from .operator_trials import WIRE, failure
from .option_pairs import malformed, monitored
from .terms import Step, Undefined


SUITE = "declaration-booleans"
PREFIX = "typed_bool_"
WRONG = (None, Undefined(), "abc")
RESUME = "$_requestResumeToken"
FIND = ("allowDiskUse", "allowPartialResults", "awaitData", "noCursorTimeout",
        "returnKey", "showRecordId", "singleBatch", "tailable")
READS = {
    "find": (*FIND, "allowSpeculativeMajorityRead", "readOnce", "mirrored", RESUME),
    "aggregate": ("allowDiskUse", "isMapReduceCommand", "$_requestReshardingResumeToken", RESUME),
    "count": ("mirrored",),
    "distinct": ("mirrored",),
    "collStats": ("numericOnly", "verbose", "waitForLock"),
}


def errors(control, field, *, manual=False, rule="declaration.optional_read"):
    for value in WRONG:
        body = malformed(control.request, field, value)
        yield Step((*WIRE, rule), body, failure(None), invalid_type=field if manual else None)


def before_last(plan, rule, *paths):
    """Check fields of the final command on the same connection."""
    *head, control = plan.steps
    for path in paths:
        head.extend(errors(control, path, rule=rule))
    return replace(plan, steps=(*head, control))


def history(command, field, side):
    label = PREFIX + command + "_" + field.lstrip("$_")
    if command == "collStats":
        plan = storage_statistics.details(label + side, {field: field == "numericOnly"})
        seed, before, valid, after = plan.steps
        return replace(plan, name=label, steps=(seed, before, *errors(valid, field), valid, after))

    plan = legacy.read(command, field, field == "allowDiskUse", "bool_" + side)
    seed, read = plan.steps
    if field == RESUME:
        read = replace(read, request={**read.request, "hint": {"$natural": 1}})
    valid = replace(read, rules=(*WIRE, "declaration.optional_control"))
    case = legacy.Case(plan.name.removeprefix("legacy_"))
    case.check([legacy.ONE, legacy.TWO])
    negatives = errors(valid, field, manual=field in FIND)
    return replace(plan, name=label, steps=(seed, *negatives, valid, *case.steps))


def histories(*, driver):
    for command, paths in READS.items():
        for path in paths:
            plan = history(command, path, "c" if driver else "w")
            yield monitored(plan, "client.optional_reads") if driver else plan
