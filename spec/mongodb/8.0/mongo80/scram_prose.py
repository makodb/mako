"""SCRAM account selection, handshake counters and password preparation in the C client."""

from . import replica
from .client import Call
from .driver_helpers import Program
from .terms import Contains, Number, ok, require, same_pattern

SUITE = "scram-negotiation"
DATABASE = "mechanisms"
SHA1 = "SCRAM-SHA-1"
SHA256 = "SCRAM-SHA-256"
MECHANISMS = (SHA1, SHA256)
ACCOUNTS = {"one": (SHA1,), "new": (SHA256,), "both": MECHANISMS}
FORMS = ("settings", "uri")
PREPARE = ("ascii", "roman")


def trials():
    for user, supported in ACCOUNTS.items():
        for mechanism in (*supported, None):
            yield user, mechanism, "plain"
    yield "one", SHA256, "plain"
    yield "new", SHA1, "plain"
    yield "absent", None, "plain"
    for user in PREPARE:
        for variant in ("normalized", "soft_hyphen"):
            yield user, SHA256, variant


def program(i, form, user, explicit, variant):
    require(form in FORMS and (user, explicit, variant) in trials(), "known negotiation case")
    supported = (SHA256,) if user in PREPARE else ACCOUNTS.get(user, ())
    selected = explicit or (SHA256 if SHA256 in supported else SHA1)
    success = selected in supported
    guessed = explicit or SHA256
    factors = {"discovery": int(explicit is None),
               "speculative": {k: int(k == guessed) for k in MECHANISMS},
               "authenticated": {k: int(success and selected == k) for k in MECHANISMS}}
    auth = {"method": form, "user": user, "variant": variant}
    if explicit:
        auth["mechanism"] = explicit
    command = {"dbStats": 1}
    request = {"api": "mongoc_database_command_simple", "database": DATABASE,
               "command": command, "loginCase": auth}
    fields = {"success": success, "counters": factors, "events": [], "opened": True}
    if success:
        fields.update(reply=ok(db=DATABASE, collections=Number(1, True), objects=Number(1, True)),
                      events=[{"name": "dbStats", "database": DATABASE, "command": Contains(command)}])
        kind = "prepare" if user in PREPARE else "explicit" if explicit else "negotiate"
    else:
        fields.update(authenticationError=True)
        kind = "denied"
    step = Call(("client.scram_" + kind,), "dbStats", request, Contains(fields, ("error",)))
    name = f"scram_{form}_{user}_{variant}_" + (explicit.lower().replace("-", "_") if explicit else "default")
    return Program(name, (step,), replica.AUTH_SINGLE, SUITE, i)


def histories():
    return [program(i, *trial) for i, trial in enumerate((form, *case) for form in FORMS for case in trials())]


def registered(plan):
    return (type(plan) is Program and type(plan.index) is int and 0 <= plan.index < 28
            and same_pattern(plan, histories()[plan.index]))
