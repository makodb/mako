"""SCRAM cache obligations, using opaque input labels and no credential values."""

from dataclasses import dataclass

from . import replica, scram_prose as scram
from .driver_helpers import Program
from .pool_events import Check
from .terms import require


SUITE = "scram-reconnect"
CASES = {
    "same_sha1": (scram.SHA1,) * 3,
    "same_sha256": (scram.SHA256,) * 3,
    "mechanisms": (scram.SHA256, scram.SHA1, scram.SHA256),
    "rotate": (scram.SHA256,) * 3,
    "refresh": (scram.SHA1,) * 3,
}


@dataclass(frozen=True)
class CacheKey:
    """Labels denote equality of inputs, never actual passwords or salts."""

    password_label: int
    salt_label: int
    iterations: int
    mechanism: str

    def __post_init__(self):
        require(all(type(i) is int and i > 0 for i in (self.password_label, self.salt_label, self.iterations))
                and self.mechanism in scram.MECHANISMS, "positive labels, iteration count and a mechanism")


def remember(cache, key, fields):
    """Accept only symbolic value shapes providing a complete credential."""
    names = {"saltedPassword", "clientKey", "serverKey"}
    require(type(key) is CacheKey and type(fields) is frozenset and fields <= names and
            ("saltedPassword" in fields or {"clientKey", "serverKey"} <= fields), "complete cached credential")
    return {**cache, key: fields}


def history(case):
    require(case in CASES, "known SCRAM reconnect pattern")
    mechanisms = CASES[case]
    change = {"rotate": "new", "refresh": "same"}.get(case)
    request = {"api": "mongoc_client_new_from_uri_with_error", "authSource": "admin",
               "username": "repeat", "mechanisms": list(mechanisms), "updateBeforeSecond": change}
    # A cached credential only avoids repeated computation. Every new socket must still authenticate.
    expected = {"opened": [True] * len(mechanisms), "success": [True] * len(mechanisms),
                "users": [[{"user": "repeat", "db": "admin"}] for _ in mechanisms],
                "commands": [["connectionStatus"] for _ in mechanisms],
                "authenticated": {m: mechanisms.count(m) for m in scram.MECHANISMS}, "discovery": 0}
    name = "scram_reconnect_" + case
    return Program(name, (Check("connectionStatus", request, ("client." + name,), expected),),
                   replica.AUTH_SINGLE, SUITE, 0)


def histories():
    return [history(case) for case in CASES]
