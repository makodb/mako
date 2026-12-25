"""Client-side validation of out-of-URI PLAIN options before any connection."""

from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains


SUITE = "plain-validation"
RULE = "client.helper_plain_nul"
MESSAGE = "cannot contain NUL characters"
SOURCE = "drivers/auth/tests/README.md"
FIELDS = ("username", "password")


def options(field):
    pair = {"username": "username", "password": "password"}
    value = pair[field]
    return {**pair, field: value[:4] + "\0" + value[4:], "authMechanism": "PLAIN"}


def histories():
    plans = []
    for i, field in enumerate(FIELDS, 1):
        request = {"field": field, "authMechanism": "PLAIN", "connect": False, "command": {"ping": 1}}
        # The only permitted network operation is a separate credential-free liveness check.
        event = {"databaseName": "admin", "command": Contains({"ping": 1}, ("saslStart", "authenticate"))}
        expect = {"acceptedControl": True, "rejected": True, "diagnostic": True,
                  "connected": False, "ping": True, "events": [event]}
        step = Check("ping", request, (RULE,), expect)
        plans.append(Program("helper_plain_nul_" + field, (step,), "standalone", SUITE, i))
    return plans
