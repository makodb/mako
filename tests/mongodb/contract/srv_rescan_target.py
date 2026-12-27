"""Poll the driver's real SRV monitor while changing one isolated DNS answer."""

from contextlib import ExitStack
import threading
import time

from mongo80 import server_routers, srv_rescans as model
from mongo80.terms import same_pattern
import deadline_samples
import srv_validator_target
import targets


class Probe:
    def __init__(self, plan, resolver_thread):
        self.dns = resolver_thread
        self.name = plan.name
        self.mode = plan.steps[0].request["mode"]
        self.phase = "initial"
        self.thread = threading.get_ident()
        self.started = time.monotonic()
        self.lock = threading.Lock()
        self.samples = []
        self.contacts = []
        self.pings = []

    def callback(self, name):
        with self.lock:
            phase = self.phase
            self.samples.append({"host": name, "phase": phase, "worker": threading.get_ident() != self.thread,
                                 "lookup": getattr(self.dns, "number", 0),
                                 "ms": int((time.monotonic() - self.started) * 1000)})
        if phase != "during" or self.mode == "allow":
            return True
        if self.mode == "exception":
            raise ValueError("rescan rejected by application")
        return {"deny": False, "string": "true", "integer": 1, "null": None}[self.mode]

    def observer(self):
        from pymongo import monitoring
        probe = self

        class Heartbeat(monitoring.ServerHeartbeatListener):
            def record(self, event, kind):
                with probe.lock:
                    host, port = event.connection_id
                    probe.contacts.append({"phase": probe.phase, "kind": kind, "host": host, "port": port})

            def started(self, event):
                self.record(event, "start")

            def succeeded(self, event):
                self.record(event, "success")

            def failed(self, event):
                self.record(event, "failure")

        return Heartbeat()

    def roster(self):
        result = []
        for host, port in self.client.topology_description.server_descriptions():
            if host != model.TARGET:
                raise ValueError("unexpected SRV endpoint")
            result.append(port)
        return sorted(result)

    def ping(self):
        from pymongo.errors import PyMongoError
        try:
            self.pings.append(self.client.admin.command("ping")["ok"] == 1)
        except PyMongoError:
            self.pings.append(False)

    def begin(self, clients):
        from pymongo import MongoClient
        self.started = time.monotonic()
        uri = "mongodb+srv://" + model.OWNER
        self.client = clients.enter_context(MongoClient(
            uri, tls=False, connect=True, heartbeatFrequencyMS=model.HEARTBEAT, srv_host_validator=self.callback,
            serverSelectionTimeoutMS=4000, event_listeners=[self.observer()]))
        self.ping()
        self.initial = self.roster()

    def transition(self, phase):
        with self.lock:
            self.phase = phase
            return int((time.monotonic() - self.started) * 1000)

    def result(self, local):
        with self.lock:
            row = {"initial": self.initial, "during": self.during, "final": self.final,
                   "local": local, "pings": list(self.pings), "switchMS": self.switched,
                   "samples": list(self.samples), "contacts": list(self.contacts)}
        return {**row, **summarize_trace(row)}


def summarize_trace(row):
    initial = [s["host"] for s in row["samples"] if s["phase"] == "initial"]
    polls = [s for s in row["samples"] if s["phase"] == "during"]
    later = [s for s in row["samples"] if s["phase"] == "recovery"]
    third = [item for item in row["contacts"] if item["port"] == model.EXPANDED[-1]]
    queries = [s["lookup"] for s in polls]
    numbers = sorted(set(queries))
    complete = (numbers == list(range(1, len(numbers) + 1)) and
                queries == [n for n in numbers for _ in model.EXPANDED])
    return {"initialCallbacks": initial, "initialMS": polls[0]["ms"] if polls else None,
            "names": all(s["host"] == model.TARGET for s in row["samples"]),
            "onWorker": bool(polls) and all(s["worker"] for s in polls + later),
            "rescans": len(numbers), "complete": complete,
            "connectedDuring": any(item["phase"] != "recovery" for item in third),
            "newHeartbeat": any(item["kind"] == "success" for item in third),
            "recoveryMS": later[0]["ms"] - row["switchMS"] if later else None}


def observe(deployment, plans):
    allowed = {p.name: p for p in model.histories()}
    if (deployment.target != "mongodb" or deployment.profile != server_routers.PROFILE or not plans
            or not all(same_pattern(p, allowed.pop(p.name, None)) for p in plans)):
        raise ValueError("invalid SRV monitoring schedules")
    first, second = deployment.router_ports
    directory = deployment.data / "third-router"
    directory.mkdir()
    third = deployment.router_stack.enter_context(
        targets.mongos(deployment.binary.with_name("mongos"), directory, deployment.endpoint))
    if len({first, second, third, deployment.port}) != 4:
        raise ValueError("distinct SRV routers required")
    return monitor(plans, (first, second, third))


def monitor(plans, ports):
    routes = {(model.TARGET, alias): actual for alias, actual in zip(model.EXPANDED, ports, strict=True)}
    change = threading.Event()
    resolver_thread = threading.local()

    def respond():
        resolver_thread.number = getattr(resolver_thread, "number", 0) + 1
        aliases = model.EXPANDED if change.is_set() else model.INITIAL
        rrset = srv_validator_target.answer(((model.TARGET + ".", n) for n in aliases), model.INTERVAL // 1000)

        class Response(list):
            pass

        result = Response(rrset)
        result.rrset = rrset
        return result

    with srv_validator_target.resolver(model.OWNER, respond, routes) as calls, ExitStack() as clients:
        probes = [Probe(plan, resolver_thread) for plan in plans]
        for probe in probes:
            probe.begin(clients)
        for probe in probes:
            probe.transition("during")
        change.set()
        # Two real TTL periods. Clients and their monitor threads run together.
        time.sleep(2 * model.INTERVAL / 1000)
        for probe in probes:
            probe.ping()
            probe.during = probe.roster()
        for probe in probes:
            probe.switched = probe.transition("recovery") if probe.mode != "allow" else None
        time.sleep(2 * model.HEARTBEAT / 1000)
        for probe in probes:
            probe.final = probe.roster()
            probe.ping()
        return {probe.name: probe.result(calls["local"]) for probe in probes}


def validate(step, sample, compared):
    phases = ("initial", "during", "recovery")
    base = {"initial", "during", "final", "local", "pings", "switchMS", "samples", "contacts"}
    if (compared or type(sample) is not dict or not base <= set(sample)
            or any(type(sample[k]) is not list for k in ("initial", "during", "final", "pings", "samples", "contacts"))
            or any(type(p) is not int for k in phases[:2] + ("final",) for p in sample[k])
            or any(type(v) is not bool for v in sample["pings"]) or type(sample["local"]) is not bool
            or (sample["switchMS"] is None) != (step.request["mode"] == "allow")
            or sample["switchMS"] is not None and (type(sample["switchMS"]) is not int
                                                   or sample["switchMS"] < step.request["waitMS"])):
        raise ValueError("invalid SRV monitoring sample")
    previous = -1
    phase = 0
    for item in sample["samples"]:
        if (type(item) is not dict or set(item) != {"host", "phase", "worker", "lookup", "ms"}
                or type(item["lookup"]) is not int or item["lookup"] < 0
                or type(item["host"]) is not str or item["phase"] not in phases or phases.index(item["phase"]) < phase
                or type(item["worker"]) is not bool or type(item["ms"]) is not int or item["ms"] < previous
                or item["phase"] == "recovery" and (sample["switchMS"] is None or item["ms"] < sample["switchMS"])):
            raise ValueError("invalid SRV callback record")
        previous, phase = item["ms"], phases.index(item["phase"])
    for item in sample["contacts"]:
        if (type(item) is not dict or set(item) != {"host", "port", "phase", "kind"}
                or item["host"] != model.TARGET or type(item["port"]) is not int
                or item["port"] not in model.EXPANDED or item["phase"] not in phases
                or item["kind"] not in ("start", "success", "failure")):
            raise ValueError("invalid SRV heartbeat record")
    # Reports sort JSON object keys. Check each typed field and the complete
    # key set without treating metadata as an ordered BSON command.
    summary = summarize_trace(sample)
    if set(sample) != base | summary.keys() or any(not same_pattern(sample[k], v) for k, v in summary.items()):
        raise ValueError("SRV callback trace disagrees with summary")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete SRV monitoring selection")
    return result
