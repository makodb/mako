"""Session and negotiation policy under one or more authentication identities."""

from . import replica, scram_prose as scram
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, require


SUITE = "session-identities"
CASES = {"lazy": ("one", "new"), "connected": ("new", "one"), "both": ("both", "new")}
MULTIPLE = "Cannot call startSession when multiple users are authenticated."


def session_policy(users, *, explicit, owner_matches=True):
    """Conditional behavior for bindings with credential changes or multiple simultaneous users."""
    require(type(users) is int and users >= 0 and type(explicit) is type(owner_matches) is bool,
            "a nonnegative principal count and two flags")
    if users > 1:
        return MULTIPLE if explicit else "omit"
    if not owner_matches:
        return "prevent-or-error"
    return "eligible"


def negotiation(specified, first):
    """Indices still requiring separate negotiation after an optional initial hello."""
    require(type(specified) is tuple and all(type(b) is bool for b in specified)
            and type(first) is bool and (not first or specified and not specified[0]),
            "explicit mechanism flags and first-credential negotiation")
    return [i for i, fixed in enumerate(specified) if not fixed and (i or not first)]


def history(mode):
    require(mode in CASES, "registered single credential transition")
    original, second = CASES[mode]
    req = {"api": "mongoc_client_new_from_uri_with_error", "identitySnapshots": True,
           "authSource": "admin", "username": original, "secondUser": second,
           "connected": mode != "lazy"}
    names = ([original] if req["connected"] else []) + [original, second, original, second]
    mechanisms = [scram.ACCOUNTS[u][-1] for u in (original, second)]
    expected = {"users": [[{"user": u, "db": "admin"}] for u in names],
                "uriOwners": [original, second], "invalidSession": True,
                "calls": len(names), "sessionCalls": len(names), "foreignCalls": 0,
                "discovery": 2, "authenticated": {m: mechanisms.count(m) for m in scram.MECHANISMS}}
    name = "session_identity_" + mode
    return Program(name, (Check("connectionStatus", req, ("client." + name,), Contains(expected)),),
                   replica.AUTH_SINGLE, SUITE, 0)


def histories():
    return [history(mode) for mode in CASES]
