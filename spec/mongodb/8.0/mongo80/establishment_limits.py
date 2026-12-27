"""Server discovery outcomes under MongoDB's connection establishment rate limiter."""

from . import fail_points, replica
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, Elements, Kind, require


SUITE = "establishment-limits"
SETTINGS = (("ingressConnectionEstablishmentRateLimiterEnabled", True),
            ("ingressConnectionEstablishmentRatePerSec", 20),
            ("ingressConnectionEstablishmentBurstCapacitySecs", 1),
            ("ingressConnectionEstablishmentMaxQueueDepth", 1))


def history(tls):
    require(type(tls) is bool, "plain or TLS variant")
    scenario = "establishment_" + ("tls" if tls else "plain")
    req = {"tls": tls, "workers": 100, "options": {"maxConnecting": 100},
           "configure": [{"setParameter": 1, key: value} for key, value in SETTINGS],
           "reset": {"setParameter": 1, SETTINGS[0][0]: False},
           "database": "test", "collection": "test",
           "query": {"$where": "function() { sleep(2000); return true; }"}}
    outcome = Contains({"tls": tls, "configured": True, "disabled": True, "seeded": True, "workers": 100,
                        "cleared": 0, "failures": Elements(Kind.NONEMPTY, minimum=10), "endpoint": True})
    step = Check("find", req, ("client." + scenario,), outcome)
    return Program(scenario, (step,), replica.CERTS if tls else fail_points.PROFILE, SUITE, 0)


def histories():
    return [history(tls) for tls in (False, True)]
