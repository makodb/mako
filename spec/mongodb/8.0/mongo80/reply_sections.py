"""Client reaction to an unsupported reply section on the private ping connection."""

from . import fail_points
from .driver_helpers import Program
from .pool_events import Check
from .terms import require


SUITE = "reply-sections"
CASES = ("ordinary", "unknown", "trailing")


def history(case):
    require(case in CASES, "registered reply section")
    req = {"api": "mongoc_database_command_simple", "database": "admin", "command": {"ping": 1},
           "observeAttempts": True, "section": case}
    ordinary = case == "ordinary"
    expected = {"success": [ordinary, True], "invalidReply": [not ordinary, False],
                "events": [["started", "succeeded" if ordinary else "failed"], ["started", "succeeded"]],
                "sockets": [0, 0 if ordinary else 1], "replies": 2, "closedBeforeReuse": not ordinary}
    name = "reply_sections_" + case
    return Program(name, (Check("ping", req, ("client." + name,), expected),), fail_points.PROFILE, SUITE, 0)


def histories():
    return [history(case) for case in CASES]
