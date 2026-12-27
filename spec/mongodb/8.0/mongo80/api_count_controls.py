"""Read-only count metadata and schema validation under each API declaration."""

from . import api_read_fields as trials, api_strict_fields as api, placement, stable_client
from .api_cursor_controls import CONFIGS
from .operator_trials import WIRE, failure
from .terms import History, Number, Step, ok


SUITE = "count-field-controls"
PREFIX = "api_count_control_"
ROWS = [{"_id": i, "group": i % 2} for i in range(1, 7)]
KEY = {"group": 1}
COLL = trials.COLL


def variants():
    yield "fields", {"fields": {"_id": 0}}
    yield "mirrored", {"mirrored": False}
    yield "enabled", {"mirrored": True}
    yield "sample", {"sampleId": trials.UUID}
    yield "combined", {"mirrored": False, "sampleId": trials.UUID, "fields": {"_id": 1}}
    yield "empty", {"encryptionInformation": trials.ENCRYPTION}
    yield "other", {"encryptionInformation": {"type": 1, "schema": {"a": "b"}}}


def trial(setting, name, fields, driver):
    config = CONFIGS[setting]
    params = stable_client.api_fields(config).fields
    label = PREFIX + setting + "_" + name
    db = ("c_" if driver else "w_") + label
    steps = []

    def issue(command, reply):
        steps.append(Step((*WIRE, "api.count_control"), {**command, **params, "$db": db}, reply))

    issue({"insert": COLL, "documents": ROWS}, ok(n=len(ROWS)))
    count = {"count": COLL, "query": KEY, "skip": 1, "limit": 2}
    result = ok(n=Number(2, True))
    issue(count, result)
    if fields:
        issue({**count, **fields}, failure(trials.SCHEMA_ERROR) if "encryptionInformation" in fields else result)
    issue(count, result)
    issue({"count": COLL, "query": KEY}, ok(n=Number(3, True)))
    issue({"find": COLL, "sort": {"_id": 1}}, placement.cursor(ROWS, db + "." + COLL))
    plan = History(label, tuple(steps))
    return api.configured(plan, "client.count_control", config) if driver else plan


def histories(*, driver):
    for setting in CONFIGS:
        if setting == "strict":
            # Use the strict suite for single-field exclusions. This baseline
            # preserves the same data and command options as the other modes.
            yield trial(setting, "baseline", {}, driver)
        else:
            for name, fields in variants():
                yield trial(setting, name, fields, driver)


def independent(plan, index):
    configured = plan.steps[0].command is None
    return index == 3 + int(configured) and plan.steps[index - 1].command == "count"
