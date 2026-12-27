"""Cumulative commit metrics scoped to one router instance."""

from . import routing
from .terms import Bind, Contains, Increment, Kind, Metric, Ref, Step, ok, require


CATEGORIES = ("noShards", "singleShard", "singleWriteShard", "readOnly", "twoPhaseCommit", "recoverWithToken")
RECOVER = "route.recovered_count"


def counter(name, baseline, amount):
    require(type(amount) is int and amount >= 0 and (not baseline or not amount), "counter delta")
    return Bind(name, Kind.COUNTER) if baseline else Increment(Ref(name, Kind.COUNTER), amount)


def categories(baseline, outcome, prefix=""):
    require((outcome is None or outcome in CATEGORIES) and not (baseline and outcome), "commit category")
    types = {}
    for name in CATEGORIES:
        chosen = int(name == outcome)
        key = prefix + name
        elapsed = (Metric(Ref(key + "Micros", Kind.COUNTER)) if chosen else
                   counter(key + "Micros", baseline, 0))
        summary = {k: counter(key + k, baseline, chosen) for k in ("initiated", "successful")}
        types[name] = Contains({**summary, "successfulDurationMicros": elapsed})
    return Contains(types)


def recovery(baseline, *, original=False):
    require(type(baseline) is bool and type(original) is bool, "router sample")
    outcome = None if baseline or original else "recoverWithToken"
    data = categories(baseline, outcome, "original" if original else "replacement")
    return Step((*routing.WIRE, RECOVER), {"serverStatus": 1, "$db": "admin"},
                ok(transactions=Contains({"commitTypes": data})))
