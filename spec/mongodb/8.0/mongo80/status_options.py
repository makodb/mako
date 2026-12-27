"""Public section selection on direct data-bearing servers."""

from dataclasses import replace

from . import replica
from .client import simple_commands
from .terms import Bind, Contains, Elements, History, Kind, Long, Ref, Step, ok

COUNTERS = ("classicCount", "classicMicros", "classicWorks", "sbeCount", "sbeMicros", "sbeNumReads")
BINS = ("classicMicros", "classicWorks", "classicNumPlans", "sbeMicros", "sbeNumReads", "sbeNumPlans")
SECTIONS = ("locks", "metrics", "repl")
BASE = {"host": Kind.NONEMPTY, "version": Kind.NONEMPTY, "process": Kind.NONEMPTY,
        "pid": Kind.COUNTER, "uptime": Kind.NONNEGATIVE_NUMBER,
        "uptimeMillis": Kind.COUNTER, "localTime": Kind.WALL_TIME}


def planning(histograms):
    planner = {field: Kind.COUNTER for field in COUNTERS}
    if histograms:
        bucket = Contains({"lowerBound": Kind.COUNTER, "count": Kind.COUNTER})
        bins = Elements(bucket, minimum=2, first=Contains({"lowerBound": Long(0)}))
        planner["histograms"] = Contains(dict.fromkeys(BINS, bins))
    required = Contains(planner, () if histograms else ("histograms",))
    return Contains({"query": Contains({"multiPlanner": required})})


def status(options, member, index):
    rules = ["wire.frame", "wire.body", "status.process", "status.sections", "status.repl"]
    required = dict(BASE)
    for field in ("host", "version", "process", "pid"):
        required[field] = Ref(field) if index else Bind(field, BASE[field])
    default = "none" not in options
    if not default:
        rules.append("status.opt_in")
    if options.get("locks", default):
        required["locks"] = Kind.DOCUMENT
    if member and options.get("repl", default):
        address = replica.MEMBER
        required["repl"] = Contains({"hosts": [address], "setName": replica.SET_NAME, "me": address,
                                     "isWritablePrimary": True, "secondary": False, "primary": address})
    if options.get("metrics", default):
        rules.append("status.planning")
        required["metrics"] = planning("metrics" not in options)
    absent = tuple(section for section in SECTIONS if section not in required)
    response = ok(**required)
    return Step(tuple(rules), {"serverStatus": 1, **options, "$db": "admin"},
                replace(response, absent=(*response.absent, *absent)))


def plan(member, *, label="raw"):
    profile = "replica" if member else "standalone"
    hide_bins = {"metrics": {"query": {"multiPlanner": {"histograms": False}}}}
    options = [{}, {"repl": 0, "locks": 0, "metrics": 0}, hide_bins, {}, {"none": 1},
               {"none": 1, "locks": 1}]
    if member:
        options.append({"none": 1, "repl": 1})
    options.append({})
    steps = tuple(status(opt, member, i) for i, opt in enumerate(options))
    return History("sections_" + label + "_" + profile, steps, profile)


def client():
    sample = plan(False, label="client")
    return simple_commands(sample.name, "client.status_sections", sample.steps)
