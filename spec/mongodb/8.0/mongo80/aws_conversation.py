"""Public MONGODB-AWS exchange shapes, using only isolated test inputs."""

from . import fail_points
from .client import Call, ComparedCall
from .driver_helpers import Program
from .terms import Contains, require


SUITE = "aws-conversation"
PREFIX = "client.aws_"
STANDARD = "sts.amazonaws.com"
HOSTS = {"regional": "sts.us-west-2.amazonaws.com", "single": "localhost", "two": "example.test",
         "last-legal": ".".join(("sts", "eu-west-1", "a" * 60, "b" * 60, "c" * 60, "d" * 58)),
         "long": ".".join(("sts", "eu-west-1", "a" * 60, "b" * 60, "c" * 60, "d" * 59)),
         "empty": "", "leading": ".test", "trailing": "sts.region.test.", "hole": "sts..test",
         "late-hole": "sts.region..test"}
SIZES = {"nonce-short": 63, "nonce-long": 65, "nonce-mismatch": 64}
CASES = ("ordinary", "temporary", "explicit-source", "uri", "incomplete", "session-only", *HOSTS, *SIZES)
REQUEST = {"api": "mongoc_collection_find_with_opts", "database": "aws_test", "collection": "docs",
           "filter": {}, "authCheck": True}


def region(host):
    require(type(host) is str and host.isascii() and 0 < len(host) <= 255 and all(host.split(".")),
            "nonempty labels and one to 255 ASCII bytes")
    return "us-east-1" if host == STANDARD or "." not in host else host.split(".")[1]


def valid_nonce(size, same_prefix):
    require(type(size) is int and size >= 0 and type(same_prefix) is bool, "nonce length and prefix relation")
    return size == 64 and same_prefix


def exchange(case, *, uri_accepted=False):
    require(case in CASES and (not uri_accepted or case == "uri"), "registered AWS example")
    if case == "uri" and not uri_accepted:
        return Contains({"success": False, "events": [], "source": "none", "hidden": True})
    started = case not in ("incomplete", "session-only")
    success = started and valid_nonce(SIZES.get(case, 64), case != "nonce-mismatch")
    host = HOSTS.get(case, STANDARD)
    resolved = None
    try:
        resolved = region(host)
    except ValueError:
        success = False
    names = ["hello"] + (["saslStart"] if started else []) + (["saslContinue", "find"] if success else [])
    return Contains({"wire": names, "events": ["find"] if success else [], "success": success,
                     "hidden": True, "source": ("uri" if uri_accepted else "environment") if success else "none",
                     "region": resolved if success else None, "temporary": case == "temporary",
                     "first": started, "final": success, "authError": not success})


def program(case):
    if case in HOSTS:
        key = "region" if case in ("regional", "single", "two", "last-legal") else "host"
    elif case in SIZES:
        key = "nonce"
    else:
        key = {"ordinary": "initial", "temporary": "session", "explicit-source": "external",
               "uri": "uri", "incomplete": "incomplete", "session-only": "incomplete"}[case]
    step = Call((PREFIX + key,), "find", {**REQUEST, "example": case}, exchange(case))
    if case == "uri":
        step = ComparedCall.alongside(step, PREFIX + "uri_c", exchange(case, uri_accepted=True))
    return Program("aws-" + case, (step,), fail_points.PROFILE, SUITE, 0)


def histories():
    return [program(case) for case in CASES]
