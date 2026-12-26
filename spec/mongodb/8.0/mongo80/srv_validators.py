"""SRV validation at MongoClient construction and first resolution."""

from . import fail_points
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, Kind, require


SUITE = "srv-validators"
CASES = {
    "default": ("default", "DB.alpha.test.", True),
    "other_default": ("default", "db.beta.test.", False),
    "suffix": ("suffix", "DB.beta.test.", True),
    "suffix_wrong": ("suffix", "db.alpha.test.", False),
    "accept": ("yes", "DB.alpha.test.", True),
    "normalized": ("yes", "XN--MNCHEN-3YA.Alpha.TEST.", True),
    "external": ("yes", "db.beta.test.", True),
    "short": ("yes", "mongo.test.", True),
    "reject": ("no", "db.alpha.test.", False),
    "wrap": ("raise", "db.alpha.test.", False),
    "not_bool": ("text", "db.alpha.test.", False),
    "integer": ("number", "db.alpha.test.", False),
    "null": ("null", "db.alpha.test.", False),
    "both": ("both", "db.beta.test.", False),
    "plain": ("plain", "db.alpha.test.", False),
    "not_callable": ("invalid", "db.alpha.test.", False),
    "signature": ("arity", "db.alpha.test.", False),
    "mixed": ("mixed", "db.alpha.test.", False),
}


def history(key):
    require(key in CASES, "pinned initial SRV validator scenario")
    mode, hostname, success = CASES[key]
    host = "mongo.test" if key == "short" else "seed.alpha.test"
    answers = [hostname] + (["other.alpha.test."] if mode == "mixed" else [])
    req = {"key": key, "owner": host, "answers": answers, "mode": mode, "srv": mode != "plain",
           "suffix": ".beta.test" if mode in ("suffix", "both") else None}
    aliases = [value.lower().removesuffix(".") for value in answers]
    called = mode in ("yes", "no", "raise", "text", "number", "null", "mixed")
    expected = {"accepted": success, "result": "ok" if success else "validation",
                "wrapped": mode == "raise", "callbacks": aliases if called else [],
                "heartbeats": Kind.POSITIVE if success else 0, "resolved": aliases if success else [],
                "targets": aliases if success else [], "pings": int(success), "local": True}
    if mode not in ("invalid", "both", "plain", "arity"):
        expected["queries"] = 1
    step = Check("ping", req, ("client.srv_validator_" + key,), Contains(expected))
    return Program("srv_validator_" + key, (step,), fail_points.PROFILE, SUITE, 0)


def histories():
    return [history(key) for key in CASES]
