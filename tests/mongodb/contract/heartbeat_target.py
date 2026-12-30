"""Measure public monitoring events on local reference deployments."""

import socketserver
import threading
import time

from ports import available_port
import client_frames
import loss
from mongo80 import heartbeat_prose as model
from mongo80 import monitor_scenarios as scenarios
from mongo80.terms import Violation
import pool_target


def startup(port, req):
    from pymongo import MongoClient, monitoring
    from pymongo.errors import ServerSelectionTimeoutError

    events = []
    lock = threading.Lock()

    def record(event):
        with lock:
            events.append(event)

    class Listener(monitoring.ServerHeartbeatListener):
        def started(self, event):
            record("started")

        def succeeded(self, event):
            record("succeeded")

        def failed(self, event):
            record("failed")

    class FirstHello(socketserver.BaseRequestHandler):
        def handle(self):
            record("connected")
            self.request.settimeout(2)
            try:
                first = loss.frame(self.request)
                if first is not None:
                    client_frames.greeting(first)
                    record("hello")
            except (OSError, ValueError, Violation):
                record("invalid")

    timed_out = False
    with socketserver.TCPServer(("127.0.0.1", available_port()), FirstHello) as peer:
        worker = threading.Thread(target=peer.serve_forever, args=(0.02,))
        worker.start()
        try:
            with MongoClient(*peer.server_address, directConnection=True, event_listeners=[Listener()],
                             **req["options"]) as client:
                try:
                    client.admin.command(req["command"])
                except ServerSelectionTimeoutError:
                    timed_out = True
        finally:
            peer.shutdown()
            worker.join()
    with MongoClient("127.0.0.1", port, directConnection=True, serverSelectionTimeoutMS=4000) as control:
        ping = control.admin.command(req["command"]).get("ok") == 1
    return {"prefix": events[:4], "selectionTimedOut": timed_out, "controlPing": ping}


class Samples:
    def __init__(self, addresses):
        self.arrivals = {address: [] for address in addresses}
        self.rtts = {address: [] for address in addresses}
        self.changed = threading.Condition()

    def listeners(self):
        from pymongo import monitoring

        class Beats(monitoring.ServerHeartbeatListener):
            def started(listener, event):
                pass

            failed = started

            def succeeded(listener, event):
                if event.awaited:
                    with self.changed:
                        self.arrivals[event.connection_id].append(time.monotonic_ns())
                        self.changed.notify_all()

        class Descriptions(monitoring.ServerListener):
            def opened(listener, event):
                pass

            closed = opened

            def description_changed(listener, event):
                with self.changed:
                    duration = event.new_description.round_trip_time
                    self.rtts[event.server_address].append(round(1000000 * duration) if duration else 0)
                    self.changed.notify_all()

        return [Beats(), Descriptions()]

    def baseline(self):
        def ready():
            return all(len(v) >= 3 for v in self.arrivals.values()) and all(self.rtts.values())

        with self.changed:
            if not self.changed.wait_for(ready, 3):
                raise Violation("missing streamed heartbeats or server description")
            intervals = [[(v[i+1] - v[i]) // 1000 for i in range(2)] for v in self.arrivals.values()]
            return intervals, min(min(v) for v in self.rtts.values())


def description(client, address):
    server = client.topology_description.server_descriptions().get(address)
    duration = server.round_trip_time if server else None
    return round(1000000 * duration) if duration else 0


def observe(ports, req):
    from mongo80.terms import same_pattern
    if (type(ports) is not tuple or not all(type(p) is int and 0 < p < 65536 for p in ports)
            or len(set(ports)) != len(ports) or not any(same_pattern(req, p.steps[0].request)
                    and len(ports) == p.steps[0].request.get("hosts", 1) for p in model.histories())):
        raise ValueError("unreviewed heartbeat schedule")
    if "install" not in req:
        return startup(ports[0], req)
    from pymongo import MongoClient
    host = "localhost" if req["replicaSeed"] else "127.0.0.1"
    addresses = tuple((host, p) for p in ports)
    samples = Samples(addresses)
    seeds = [f"{host}:{p}" for host, p in addresses]
    options = {"serverSelectionTimeoutMS": 6000, "socketTimeoutMS": 6000}
    with MongoClient(*addresses[0], directConnection=True, **options) as admin, \
            MongoClient(seeds, event_listeners=samples.listeners(), **req["options"], **options) as client:
        discovered = client[req["database"]][req["collection"]].find_one(req["filter"])
        time.sleep(req["baselineMS"] / 1000)
        intervals, minimum = samples.baseline()
        before = description(client, addresses[0])
        control = pool_target.Control(admin, req)
        control.enable(True)
        try:
            start = time.monotonic_ns()
            while True:
                delayed = description(client, addresses[0])
                elapsed = (time.monotonic_ns() - start) // 1000
                if delayed > req["aboveUS"] or elapsed >= 1000 * req["deadlineMS"]:
                    break
                time.sleep(.025)
        finally:
            control.enable(False)
        return {**control.results, "find": discovered is None, "intervalsUS": intervals, "descriptionMinUS": minimum,
                "initialUS": before, "delayedUS": delayed, "elapsedUS": elapsed}


def measurement(plan, result):
    data = {k: v for k, v in result.items() if k not in ("install", "off")}
    if "install" in result:
        data["entries"] = int(result["off"]["count"] - result["install"]["count"])
    return {"history": plan.name, "sample": data}


def summarize(records, observed):
    from mongo80.terms import check

    monitored = {model.PERIOD, model.ORDER, *scenarios.RULES}
    planned = [(name, step) for name, _, step in observed if monitored.intersection(step.rules)]
    if type(records) is not list or len(records) != len(planned):
        raise ValueError("missing or extra heartbeat observations")
    for row, (name, step) in zip(records, planned, strict=True):
        if (type(row) is not dict or set(row) != {"history", "sample"}
                or row["history"] != name or type(row["sample"]) is not dict):
            raise ValueError("invalid heartbeat observation")
        observed_values = row["sample"].copy()
        if scenarios.READY in step.rules:
            callbacks = observed_values.get("callbacks")
            if (type(callbacks) is not list or not all(type(c) is str for c in callbacks)
                    or not all(v is observed_values.get(k) for k, v in scenarios.order(callbacks).items())):
                raise ValueError("inconsistent pool recovery sequence")
        if scenarios.SLEEP in step.rules and type(observed_values.get("elapsedUS")) is not int:
            raise ValueError("invalid monitor sleep duration")
        if model.PERIOD in step.rules:
            count = observed_values.pop("entries", 0)
            samples = observed_values.get("intervalsUS")
            if (type(count) is not int or count <= 0
                    or any(type(observed_values.get(key)) is not int
                           for key in ("descriptionMinUS", "initialUS", "delayedUS", "elapsedUS"))
                    or type(samples) is not list or any(
                        type(pair) is not list or any(type(n) is not int for n in pair) for pair in samples)):
                raise ValueError("invalid streaming heartbeat sample")
        try:
            check({k: v for k, v in step.expect.items() if k not in ("install", "off")}, observed_values, {})
        except Violation as error:
            raise ValueError("unverified heartbeat observation") from error
    return records
