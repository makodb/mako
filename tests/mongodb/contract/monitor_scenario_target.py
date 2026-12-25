"""Fresh application clients on known unavailable seeds and private failCommand deployments."""

from contextlib import ExitStack
import socket
import threading
import time

from mongo80 import monitor_scenarios as model
from mongo80.terms import Violation
import pool_target


class Events:
    def __init__(self):
        self.condition = threading.Condition()
        self.events = []
        self.failed = set()

    def record(self, event, seed=None):
        with self.condition:
            self.events.append(event)
            if seed is not None:
                self.failed.add(seed)
            self.condition.notify_all()

    def through(self, event, start=0):
        with self.condition:
            if not self.condition.wait_for(lambda: event in self.events[start:], 10):
                raise Violation("monitor callback did not arrive")
            return self.events[:]

    def listeners(self):
        from pymongo import monitoring
        log = self

        class Beats(monitoring.ServerHeartbeatListener):
            def started(self, event):
                pass

            def succeeded(self, event):
                log.record("succeeded")

            def failed(self, event):
                log.record("failed", event.connection_id)

        class Pool(monitoring.ConnectionPoolListener):
            def pool_ready(self, event):
                log.record("ready")

            def pool_cleared(self, event):
                log.record("cleared")

            def ignore(self, event):
                pass

            pool_created = pool_closed = ignore
            connection_created = connection_ready = connection_closed = ignore
            connection_check_out_started = connection_check_out_failed = ignore
            connection_checked_out = connection_checked_in = ignore

        return [Beats(), Pool()]


def unavailable(admin, req):
    from pymongo import MongoClient
    from pymongo.errors import ServerSelectionTimeoutError

    log = Events()
    with ExitStack() as stack:
        seeds = []
        for _ in range(req["seeds"]):
            held = stack.enter_context(socket.socket())
            held.bind(("127.0.0.1", 0))  # Reserved for this test, never listening.
            seeds.append(held.getsockname())
        client = stack.enter_context(MongoClient([f"{host}:{port}" for host, port in seeds],
                                                event_listeners=log.listeners(), **req["options"]))
        timed_out = False
        try:
            client.admin.command(req["command"])
        except ServerSelectionTimeoutError:
            timed_out = True
        with log.condition:
            failed = len(log.failed.intersection(seeds))
    return {"constructed": True, "selectionTimeout": timed_out, "failedSeeds": failed,
            "control": admin.admin.command(req["command"]).get("ok") == 1}


def timed(port, control, req):
    from pymongo import MongoClient
    control.enable(True)
    try:
        with MongoClient("127.0.0.1", port, **req["options"]) as client:
            start = time.monotonic_ns()
            result = client.admin.command(req["command"])
            elapsed = (time.monotonic_ns() - start) // 1000
    finally:
        control.enable(False)
    return {**control.results, "ping": result.get("ok") == 1, "elapsedUS": elapsed}


def recovery(port, control, req):
    from pymongo import MongoClient
    log = Events()
    with MongoClient("127.0.0.1", port, event_listeners=log.listeners(), **req["options"]) as client:
        initial = log.through("ready")
        control.enable(True)
        try:
            events = log.through("ready", len(initial))
            result = client.admin.command(req["command"])
        finally:
            control.enable(False)
    return {**control.results, "ping": result.get("ok") == 1, "callbacks": events,
            **model.order(events)}


def observe(port, plan):
    if type(port) is not int or not 0 < port < 65536 or not model.registered(plan):
        raise ValueError("private monitor program required")
    from pymongo import MongoClient
    step, = plan.steps
    req = step.request
    with MongoClient("127.0.0.1", port, directConnection=True, serverSelectionTimeoutMS=5000,
                     socketTimeoutMS=10000) as admin:
        if model.UNAVAILABLE in step.rules:
            return unavailable(admin, req)
        control = pool_target.Control(admin, req)
        if model.SLEEP in step.rules:
            result = timed(port, control, req)
        else:
            result = recovery(port, control, req)
        result["entries"] = int(result["off"]["count"] - result["install"]["count"])
        return result
