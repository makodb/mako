"""Check the identity and validity interval of the server's stapled status."""

from . import ocsp_prose
from .client import Call
from .driver_helpers import Program
from .terms import require, same_pattern


SUITE = "ocsp-staples"
CASES = ("current", "sibling", "expired", "future")


def validity(this_update, next_update, now):
    require(this_update < next_update, "positive OCSP status interval")
    if now < this_update:
        return "future"
    return "current" if now < next_update else "expired"


def histories():
    result = []
    for case in CASES:
        fixture = {"algorithm": "rsa", "signer": "issuer", "status": "good",
                   "mustStaple": False, "mode": "default", "staple": case}
        request = {"api": "mongoc_database_command_simple", "database": "admin",
                   "command": {"ping": 1}, "ocspFixture": fixture}
        accept = case == "current"
        expected = {"sameCertificate": case != "sibling", "window": "current" if case == "sibling" else case,
                    "success": accept, "acknowledged": accept, "selectionFailure": not accept,
                    "statusError": not accept, "statusRequests": 0, "events": ["ping"] if accept else [],
                    "greetings": int(accept), "pings": int(accept)}
        rule = "client.ocsp_staple_" + case
        call = Call((rule,), "ping", request, expected)
        result.append(Program("ocsp_staple_" + case, (call,), ocsp_prose.ONLINE, SUITE, len(result)))
    return result


def registered(plan):
    return (type(plan) is Program and type(plan.index) is int and 0 <= plan.index < len(CASES)
            and same_pattern(plan, histories()[plan.index]))
