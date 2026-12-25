"""Connection monitoring prose on private MongoDB deployments."""

from . import replica
from .pool_events import Check, Program
from .terms import Bind, Kind, Number, Ref


SUITE = "connection-monitoring-and-pooling/prose"
OPTIONS = "client.pool_options"
SUBSCRIBE = "client.pool_subscription"
ERROR = "client.pool_setup_error"
SETTINGS = {"maxPoolSize": 7, "minPoolSize": 1, "maxIdleTimeMS": 21000,
            "maxConnecting": 3, "waitQueueTimeoutMS": 4500}


def options(uri):
    mode = "uri" if uri else "arguments"
    req = {"options": dict(SETTINGS), "mode": mode, "ping": {"ping": 1}}
    settings = {key: Number(n) for key, n in SETTINGS.items()}
    # One entry for each of three distinct seed addresses, irrespective
    # of the ordering of background discovery.
    pools = [{"member": i, "options": settings} for i in range(3)]
    connection = Bind("active", Kind.POSITIVE)
    expected = {"client": settings, "pools": pools, "ping": True,
                "checkout": ["started", {"out": connection}, {"in": Ref("active")}]}
    step = Check("ping", req, (OPTIONS, SUBSCRIBE), expected)
    return Program("pool-options-" + mode, (step,), replica.VOTERS, SUITE, int(uri))


def setup_error():
    # Allow the first monitor greeting to complete, then close the
    # application handshake before it reaches the standalone.
    req = {"options": {"appname": "pool-setup-error", "serverMonitoringMode": "poll",
                       "retryReads": False, "heartbeatFrequencyMS": 60000},
           "skip": 1, "times": 1, "fault": {"closeConnection": True}, "ping": {"ping": 1}}
    expected = {"skipped": 1, "applied": 1, "sent": False, "networkError": True,
                "checkout": ["started", {"failed": "connectionError"}]}
    return Program("pool-setup-error", (Check("ping", req, (ERROR,), expected),), "standalone", SUITE, 2)


def histories():
    return [options(False), options(True), setup_error()]
