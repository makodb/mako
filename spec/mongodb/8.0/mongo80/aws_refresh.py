"""Credential-source selection and cache transitions without contacting AWS.

The states hold only a source label and expiration time. A tick is
one millisecond. A miss returns an independent request, with no wait
for other callers to finish. A completion replaces the slot in one
transition.
"""

from dataclasses import dataclass

from . import aws_conversation as login, fail_points
from .client import Call
from .driver_helpers import Program
from .terms import Contains, require


SUITE = "aws-refresh"
WINDOW = 300_000
ENDPOINTS = ("web-identity", "ecs", "ec2")
SOURCES = ("custom", "environment", *ENDPOINTS)
DYNAMIC = "client.aws_dynamic"
UNCACHED = "client.aws_uncached"
FAILED = "client.aws_rejected"


@dataclass(frozen=True)
class Slot:
    source: str
    expires: int

    def __post_init__(self):
        require(self.source in ENDPOINTS and type(self.expires) is int and self.expires >= 0,
                "endpoint source with an absolute expiry")


def begin(slot, now, *, custom=False, key=False, secret=False, session=False, file=False, role=False, task=False):
    require(type(now) is int and now >= 0 and (slot is None or type(slot) is Slot)
            and all(type(b) is bool for b in (custom, key, secret, session, file, role, task)),
            "clock, cache and credential presence flags")
    if custom:
        return "custom"
    if slot and slot.expires - now > WINDOW:
        return "cached"
    if key or secret or session:
        return "environment" if key and secret else "error"
    if file and role:
        return "web-identity"
    return "ecs" if task else "ec2"


def complete(slot, now, selected, *, authorized, expires=None):
    require(selected in (*SOURCES, "cached", "error") and type(authorized) is bool
            and type(now) is int and now >= 0 and (slot is None or type(slot) is Slot)
            and (expires is None or selected in ENDPOINTS and type(expires) is int and expires >= 0),
            "one atomic provider completion")
    if not authorized or selected == "error":
        return None
    if selected in ENDPOINTS and expires is not None and expires - now > WINDOW:
        return Slot(selected, expires)
    if slot and slot.expires - now > WINDOW:
        return slot
    return None


def program(case):
    require(case in ("add", "remove", "denied"), "fixed environment change")
    first = dict(login.exchange("temporary" if case == "remove" else "ordinary").fields)
    if case == "denied":
        first.update(authError=False, success=False, events=[], wire=first["wire"][:-1])
    second = dict(login.exchange("ordinary" if case == "remove" else "temporary").fields, source="updated")
    first["errorCode"] = 18 if case == "denied" else None
    second["errorCode"] = None
    rules = (DYNAMIC, UNCACHED, FAILED) if case == "denied" else (DYNAMIC, UNCACHED)
    expected = Contains({"sessions": [first, second], "hidden": True})
    step = Call(rules, "find", {**login.REQUEST, "rotation": case}, expected)
    return Program("aws-refresh-" + case, (step,), fail_points.PROFILE, SUITE, 0)


def histories():
    return [program(case) for case in ("add", "remove", "denied")]
