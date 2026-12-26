"""Release test probes of effective settings before the first server selection."""

from .driver_runtime import call
from .terms import Long, require

TOPOLOGY = "client.discovery_defaults"
LIMIT = "client.discovery_minimum"
SOCKET = "client.discovery_socket"
ZERO = "client.discovery_zero"
OPTIONS = (("heartbeatFrequencyMS", 500), ("heartbeatFrequencyMS", 501), ("heartbeatFrequencyMS", 7500),
           ("serverSelectionTimeoutMS", 1033), ("localThresholdMS", 7), ("connectTimeoutMS", 603),
           ("serverSelectionTryOnce", True), ("serverSelectionTryOnce", False),
           ("localThresholdMS", 0), ("serverSelectionTimeoutMS", 0), ("connectTimeoutMS", 0))
IDLE = (("socketCheckIntervalMS", 0), ("socketCheckIntervalMS", 147))
BASE = "mongodb://127.0.0.1/"


def probe(pooled, options):
    require(type(pooled) is bool and type(options) is dict, "one client kind and an option map")
    require(all(any(key == k and value == v and type(value) is type(v)
                    for k, v in (*OPTIONS, *(() if pooled else IDLE)))
                for key, value in options.items()), "one of the declared topology settings")
    settings = {"single": not pooled, "tryOnce": not pooled and options.get("serverSelectionTryOnce", True),
                "minimumMS": Long(500),
                "heartbeatMS": Long(options.get("heartbeatFrequencyMS", 10000 if pooled else 60000)),
                "thresholdMS": Long(options.get("localThresholdMS", 15)),
                "selectionMS": Long(options.get("serverSelectionTimeoutMS") or 30000),
                "connectMS": Long(options.get("connectTimeoutMS") or 10000)}
    if not pooled:
        settings["socketMS"] = Long(options.get("socketCheckIntervalMS") or 5000)
    query = "&".join(f"{k}={str(v).lower()}" for k, v in options.items())
    name = "client_pool_new" if pooled else "client_new_from_uri"
    rule = ZERO if any(type(v) is int and v == 0 for v in options.values()) else (
        SOCKET if "socketCheckIntervalMS" in options else TOPOLOGY)
    return call(name, rule, settings, initialSettings=BASE + ("?" + query if query else ""))


def histories():
    from .library import program
    for pooled in (False, True):
        prefix = "settings-" + ("pool" if pooled else "single")
        yield program(prefix + "-default", probe(pooled, {}))
        for key, value in (*OPTIONS, *(() if pooled else IDLE)):
            yield program(f"{prefix}-{key}-{value}", probe(pooled, {key: value}))
        combined = dict(OPTIONS[2:7])
        if not pooled:
            combined.update(IDLE[1:])
        yield program(prefix + "-combined", probe(pooled, combined))
    for ms in (-1, 0, 499, 500, 501):
        uri = BASE + f"?heartbeatFrequencyMS={ms}"
        yield program(f"settings-period-{ms}", call("uri_new", LIMIT, ms >= 500, initialSettings=uri))
