"""Select across an idle interval, keeping the driver's probe off the APM stream."""

from dataclasses import dataclass, replace

from . import apm
from .client import Call, ClientHistory, event
from .client_batches import GREETING
from .terms import Contains, Long, require


SUITE = "idle-connection"
API = "mongoc_collection_find_with_opts"
CHANGED = "mongoc_apm_set_server_changed_cb"
TABLE = (apm.NEW, CHANGED, apm.INSTALL, apm.FREE)
CLOSE = "mongoc_client_destroy"
APIS = (API, *TABLE, CLOSE)
DELAY = 100
SHORT = 25
CONTROL = "client.idle_before"
REUSE = "client.idle_reuse"
RECOVER = "client.idle_reselect"


def changed(before, after):
    prefix = "mongoc_apm_server_changed_get_"
    return {prefix + name: value for name, value in
            (("context", True), ("host", True), ("previous_description", before), ("new_description", after))}


def observe(call, events):
    request = {**call.request, "observeDiscovery": True, "observeApm": True}
    fields = {**call.expect.fields, "events": [], "callbacks": [], "discovery": events}
    return replace(call, request=request, expect=replace(call.expect, fields=fields))


@dataclass(frozen=True)
class Case:
    interval: int | None
    failure: str | None = None
    monitor: bool = False

    def __post_init__(self):
        require(type(self.monitor) is bool
                and (self.interval is None or type(self.interval) is int and self.interval in (0, SHORT, 5000))
                and (self.failure is None or self.interval == SHORT and self.failure in ("error", "close")),
                "registered idle interval and peer outcome")

    @property
    def name(self):
        option = "default" if self.interval is None else str(self.interval)
        name = "peer_idle_" + option + "_" + (self.failure or "success")
        return name + ("_sdam" if self.monitor else "")

    @property
    def rules(self):
        return (RECOVER if self.failure else REUSE if self.interval == SHORT else CONTROL,)

    @property
    def parameters(self):
        return {"idleMS": DELAY, "socketCheckIntervalMS": self.interval, "afterCall": 1 + (len(TABLE) if self.monitor else 0)}

    def hello(self):
        return {"ok": 1.0, "ismaster": True, "helloOk": True, "minWireVersion": 0, "maxWireVersion": 25,
                "maxWriteBatchSize": 100000, "maxBsonObjectSize": 16777216, "maxMessageSizeBytes": 48000000}

    def reconnect(self):
        if self.failure:
            return {"after": 2, "handshake": GREETING, "limits": self.hello()}

    def compile(self):
        calls, wire = [], []
        if self.monitor:
            for api in TABLE:
                step = replace(apm.registration(api), rules=self.rules)
                calls.append(observe(step, []) if api in (apm.INSTALL, apm.FREE) else step)
        collection = "idle_reads"
        absent = ("lsid", "txnNumber", "readConcern", "writeConcern")
        for key in (1, 2):
            if key == 2 and self.interval == SHORT:
                internal = {"name": "ping", "database": "admin", "command": Contains({"ping": 1}, absent)}
                result = {"ok": 1.0}
                if self.failure == "error":
                    result = {"ok": 0.0, "code": 2, "errmsg": "probe rejected"}
                wire.append((internal, None if self.failure == "close" else result))
            query = {"_id": key}
            started = event({"find": collection, "filter": query}, absent)
            args = {"api": API, "collection": collection, "filter": query}
            rows = [query]
            expected = Contains({"success": True, "events": [started], "rows": rows}, ("error",))
            step = Call(self.rules, "find", args, expected)
            if self.monitor:
                transitions = [changed("Unknown", "Standalone")] if key == 1 else []
                if key == 2 and self.failure:
                    transitions = [changed("Standalone", "Unknown"), changed("Unknown", "Standalone")]
                step = observe(step, transitions)
            calls.append(step)
            cursor = {"id": Long(0), "ns": "contract." + collection, "firstBatch": rows}
            wire.append((started, {"ok": 1.0, "cursor": cursor}))
        if self.monitor:
            close = Call(self.rules, None, {"api": CLOSE}, Contains({"success": True}, ("error",)))
            calls.append(observe(close, []))
        return ClientHistory(self.name, tuple(calls)), tuple(wire)


COMMANDS = (*(Case(i) for i in (None, 0, 5000, SHORT)), Case(SHORT, "error"), Case(SHORT, "close"))
CASES = (*COMMANDS, *(replace(case, monitor=True) for case in COMMANDS))
