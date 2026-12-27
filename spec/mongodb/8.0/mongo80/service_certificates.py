"""TLS identity of the services behind a private load balancer."""

from . import replica
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, require


SUITE = "service-certificates"
NAMES = {"dns": "localhost", "address": "127.0.0.1", "mismatch": "elsewhere.invalid"}


def history(case):
    require(case in NAMES, "one private service name")
    mismatch = case == "mismatch"
    req = {"host": NAMES[case], "connections": 2 if mismatch else 4,
           "hello": {"hello": 1, "$db": "admin", "loadBalanced": True}}
    if not mismatch:
        req.update(api="mongoc_client_command_simple", database="admin", command={"ping": 1})
    expected = {"verification": ["mismatch"] * 2 if mismatch else ["valid"] * 4,
                "greetings": 0 if mismatch else 4, "services": [] if mismatch else [0, 1, 0, 1],
                "native": [] if mismatch else [True, True]}
    name = "service_certificate_" + case
    return Program(name, (Check("hello", req, ("client." + name,), Contains(expected)),),
                   replica.AUTH_BALANCED, SUITE, 0)


def histories():
    return [history(case) for case in NAMES]
