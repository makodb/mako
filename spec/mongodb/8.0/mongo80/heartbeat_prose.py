"""Streaming heartbeats, separate round-trip measurements and callback order."""

from . import fail_points, server_faults, server_retries, server_routers
from .driver_helpers import Program
from .pool_events import Check
from .terms import Advanced, Bind, Distance, Kind, Ref, ok


SUITE = "heartbeat-prose"
PERIOD = "client.helper_heartbeat_period"
ROUND_TRIP = "client.helper_heartbeat_rtt"
ORDER = "client.helper_heartbeat_start"
TOPOLOGIES = (("standalone", fail_points.PROFILE), ("replica", server_faults.PROFILE),
              ("routers", server_routers.PROFILE))


def stream(name, profile, index):
    app = "streamingRttTest"
    hosts = 2 if profile == server_routers.PROFILE else 1
    request = {"database": "sdam", "collection": "items", "filter": {},
               "options": {"heartbeatFrequencyMS": 500, "appname": app, "serverMonitoringMode": "stream"},
               "hosts": hosts, "replicaSeed": profile == server_faults.PROFILE,
               "baselineMS": 2000, "deadlineMS": 10000, "aboveUS": 250000,
               "install": server_retries.fail("hello", 1000, blockConnection=True, blockTimeMS=500, appName=app),
               "off": server_faults.OFF}
    count = Bind("delayedHellos", Kind.NONNEGATIVE)
    # An observation band for the approximate 500 ms cadence in this test.
    interval = Distance(250000, 1000000)
    expected = {"install": ok(count=count), "off": ok(count=Advanced(Ref(count.name, count.kind))),
                "find": True, "intervalsUS": [[interval, interval] for _ in range(hosts)],
                "descriptionMinUS": Kind.POSITIVE, "initialUS": Distance(1, request["aboveUS"]),
                "delayedUS": Distance(request["aboveUS"] + 1, 10000000),
                "elapsedUS": Distance(1, 1000 * request["deadlineMS"])}
    step = Check("find", request, (PERIOD, ROUND_TRIP), expected)
    return Program("helper_streaming_" + name, (step,), profile, SUITE, index)


def startup():
    request = {"options": {"serverSelectionTimeoutMS": 500}, "command": {"ping": 1}}
    expected = {"prefix": ["started", "connected", "hello", "failed"], "selectionTimedOut": True,
                "controlPing": True}
    step = Check("ping", request, (ORDER,), expected)
    return Program("helper_before_monitor_socket", (step,), "standalone", SUITE, 0)


def histories():
    return [startup(), *(stream(name, profile, i) for i, (name, profile) in enumerate(TOPOLOGIES, 1))]
