"""Multi-threaded server selection on two routers within one latency window."""

from . import server_faults, server_retries, server_routers
from .driver_helpers import Program
from .pool_events import Check
from .terms import Advanced, Bind, Distance, Kind, Ref, ok


SUITE = "router-selection"
RULE = "client.helper_router_load"
NAME = "helper_router_selection"


def program():
    app = "loadBalancingTest"
    request = {"database": "selection", "collection": "items", "filter": {},
               "threads": 10, "delayed": 10, "ordinary": 100,
               "options": {"appname": app, "localThresholdMS": 30000,
                           "minPoolSize": 10, "maxPoolSize": 10},
               "install": server_retries.fail("find", 10000, blockConnection=True, blockTimeMS=500, appName=app),
               "off": server_faults.OFF}
    counter = Bind("hits", Kind.NONNEGATIVE)
    expected = {"install": ok(count=counter), "off": ok(count=Advanced(Ref(counter.name, counter.kind))),
                "ready": [10, 10], "matchedEntries": True,
                "delayed": {"total": 100, "first": Distance(0, 24), "second": Distance(76, 100)},
                "ordinary": {"total": 1000, "first": Distance(400, 600), "second": Distance(400, 600)}}
    step = Check("find", request, (RULE,), expected)
    return Program(NAME, (step,), server_routers.PROFILE, SUITE, 0)
