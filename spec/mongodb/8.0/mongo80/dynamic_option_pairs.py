"""The two manual placeholders are a BSON key and an inline query document."""

from dataclasses import replace

from . import routing, settings
from .operator_trials import failure
from .option_pairs import monitored
from .terms import History, Number, ok, same_pattern


PREFIX = "dynamic_value_"
SUITE = "dynamic-option-values"
PARAMETER = "<parameter>"
FILTER = "<filter>"
SCOPE = {"getParameter": (PARAMETER,), "currentOp": (FILTER,)}
UNKNOWN = "missingContractParameter"
NAMESPACE = "absent.unused"


def parameter():
    # Keep the marker identical for the name comparison. Establish
    # independently that a different marker does not change the value.
    s = settings.Settings("marker")
    s.get("logLevel", marker=0)
    s.get("logLevel", marker=1)
    wrong = failure(72)
    expected = replace(wrong, fields={**wrong.fields, "errmsg": "no option found to get"},
                       absent=(*wrong.absent, "logLevel", UNKNOWN))
    bad = routing.admin("option.parameter_name", {"getParameter": 1, UNKNOWN: 1}, expected)
    first, control = s.m.steps
    return History(PREFIX + "parameter", (first, bad, control))


def selector():
    first = routing.admin("backup.filter", {"currentOp": 1, "ns": NAMESPACE}, ok(inprog=[]))
    wrong = failure(None)
    expected = replace(wrong, absent=(*wrong.absent, "inprog"))
    bad = routing.admin("option.inline_filter", {"currentOp": 1, "ns": {"$in": NAMESPACE}}, expected)
    good = routing.admin("option.inline_filter", {"currentOp": 1, "ns": {"$in": [NAMESPACE]}}, ok(inprog=[]))
    return History(PREFIX + "selector", (first, bad, good))


def pair(path, good, bad):
    """Only the named, isolated value changes. No omitted option can qualify."""
    if path == PARAMETER and "option.parameter_name" in bad.rules:
        _, invalid, valid = parameter().steps
    elif path == FILTER and "option.inline_filter" in bad.rules:
        _, invalid, valid = selector().steps
    else:
        return False
    return same_pattern(good, valid) and same_pattern(bad, invalid)


def independent(plan, index):
    fields = plan.steps[index - 1].expect.fields
    return index == 2 and (fields.get("success") is False or fields.get("ok") == Number(0))


def histories(*, driver):
    for plan in (parameter(), selector()):
        yield monitored(plan, "client.dynamic_option") if driver else plan
