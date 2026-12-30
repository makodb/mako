"""Apply one loss before write dispatch and inspect the error returned by PyMongo."""

from concurrent.futures import ThreadPoolExecutor
import socketserver
import threading
import time

from ports import available_port
from mongo80 import prewrite_labels as model
from mongo80.terms import same_pattern, Violation
import deadline_samples
import loss
import wire


class Gate(socketserver.BaseRequestHandler):
    def handle(self):
        gate = self.server
        self.request.settimeout(12)
        try:
            with wire.connect(gate.port) as upstream:
                first = True
                while (request := loss.frame(self.request)) is not None:
                    name = loss.command(request)
                    hello = name in (None, "hello", "ismaster", "isMaster")
                    if first and not hello or not hello and name not in ("find", "insert", "endSessions"):
                        raise Violation("unexpected pre-write request")
                    if first and not gate.discovered.is_set():
                        gate.discovered.set()
                    elif first and gate.fault == "connect" and (not gate.lost.is_set() or not gate.recover):
                        gate.count += 1
                        gate.lost.set()
                        return
                    elif name == "find":
                        gate.holder.set()
                        if not gate.writer.wait(6):
                            raise Violation("writer did not arrive")
                        # Let checkout-start return before the queued writer loses its pool.
                        time.sleep(0.1)
                        gate.waiting = not gate.completed.is_set()
                        gate.count += 1
                        gate.lost.set()
                        return
                    if name == "insert":
                        gate.inserts += 1
                    first = False
                    upstream.sendall(request)
                    reply = loss.frame(upstream)
                    if not reply:
                        raise Violation("missing pre-write response")
                    self.request.sendall(reply)
        except (OSError, ValueError, Violation) as exc:
            gate.errors.append(str(exc))


def application(gate, req):
    from pymongo import MongoClient, monitoring
    from pymongo.errors import ConnectionFailure, PyMongoError, ServerSelectionTimeoutError
    checkout, kinds, clear = [], [], []
    overloaded = retryable = message = False
    active = threading.local()

    class Monitor(monitoring.ServerHeartbeatListener):
        def started(self, event):
            if gate.lost.is_set() and not req["recover"]:
                gate.blocked.set()
                gate.release.wait(6)

        def succeeded(self, event):
            pass

        failed = succeeded

    class Pool(monitoring.ConnectionPoolListener):
        def connection_check_out_started(self, event):
            if getattr(active, "writing", False):
                checkout.append("start")
                gate.writer.set()

        def connection_check_out_failed(self, event):
            if getattr(active, "writing", False):
                checkout.append(event.reason)

        def connection_checked_out(self, event):
            if getattr(active, "writing", False):
                checkout.append("out")

        def connection_checked_in(self, event):
            if getattr(active, "writing", False):
                checkout.append("in")

        def pool_cleared(self, event):
            clear.append(event.address)

        def pool_created(self, event):
            pass

        pool_closed = pool_ready = connection_created = connection_closed = connection_ready = pool_created

    class Writes(monitoring.CommandListener):
        def started(self, event):
            if event.command_name == "insert":
                kinds.append("txnNumber" in event.command and "lsid" in event.command)

        def succeeded(self, event):
            pass

        failed = succeeded

    def holder():
        try:
            coll.find_one({"_id": 0})
            return False
        except ConnectionFailure:
            return True

    with MongoClient(*gate.server_address, directConnection=True, **req["options"],
                     event_listeners=[Monitor(), Pool(), Writes()]) as client, ThreadPoolExecutor(1) as pool:
        coll = client[req["database"]][req["collection"]]
        pending = pool.submit(holder) if req["fault"] == "queue" else None
        if pending and not gate.holder.wait(6):
            raise Violation("sole reader did not arrive")
        active.writing = True
        try:
            row = coll.insert_one(req["document"].copy())
            outcome, label = ("ok" if row.acknowledged else "other"), False
        except PyMongoError as exc:
            label = exc.has_error_label("RetryableWriteError")
            overloaded = exc.has_error_label("SystemOverloadedError")
            retryable = exc.has_error_label("RetryableError")
            host, port = gate.server_address
            prefix = f"Connection pool for {host}:{port} was cleared because another operation failed with: "
            diagnostic = str(exc)
            message = diagnostic.startswith(prefix) and len(diagnostic) > len(prefix)
            diagnostic = diagnostic.lower()
            if clear and "pool" in diagnostic and ("cleared" in diagnostic or "paused" in diagnostic):
                outcome = "cleared"
            elif isinstance(exc, ServerSelectionTimeoutError):
                outcome = "selection"
            else:
                outcome = "network" if isinstance(exc, ConnectionFailure) else "other"
        finally:
            active.writing = False
            gate.completed.set()
            gate.release.set()
        failed = pending.result(timeout=6) if pending else False
        return {"outcome": outcome, "label": label, "overload": overloaded, "retryable": retryable,
                "message": message, "checkout": checkout, "commands": gate.inserts,
                "numbered": kinds == [True], "cleared": len(clear), "waiting": gate.waiting,
                "lost": gate.count, "holderFailed": failed, "blocked": gate.blocked.is_set()}


def observe(ports, req):
    if (type(ports) is not tuple or len(ports) != 1 or type(ports[0]) is not int or not 0 < ports[0] < 65536
            or not any(same_pattern(req, p.steps[0].request) for p in model.histories())):
        raise ValueError("unregistered pre-write failure")
    from pymongo import MongoClient
    with socketserver.ThreadingTCPServer(("127.0.0.1", available_port()), Gate) as gate:
        gate.port, gate.fault, gate.errors = ports[0], req["fault"], []
        gate.inserts, gate.waiting = 0, False
        gate.recover, gate.count = req["recover"], 0
        for field in ("writer", "completed", "lost", "release", "holder", "discovered", "blocked"):
            setattr(gate, field, threading.Event())
        thread = threading.Thread(target=gate.serve_forever, args=(0.01,))
        thread.start()
        try:
            row = application(gate, req)
        finally:
            gate.release.set()
            gate.shutdown()
            thread.join()
    if gate.errors:
        raise Violation(gate.errors[0])
    with MongoClient("127.0.0.1", ports[0], directConnection=True) as setup:
        row["stored"] = [v["_id"] for v in setup[model.DB][model.COLL].find()]
    return row


def validate(step, sample, compared):
    flags = {"label", "overload", "retryable", "numbered", "holderFailed", "blocked", "waiting", "message"}
    counts = {"lost", "cleared", "commands"}
    if (type(sample) is not dict or set(sample) != flags | counts | {"outcome", "checkout", "stored"}
            or any(type(sample[k]) is not bool for k in flags)
            or any(type(sample[k]) is not int or sample[k] < 0 for k in counts)
            or sample["outcome"] not in ("ok", "selection", "cleared", "network", "other")
            or type(sample["stored"]) is not list or any(type(i) is not int for i in sample["stored"])
            or type(sample["checkout"]) is not list
            or any(v not in ("start", "connectionError", "timeout", "poolClosed", "out", "in")
                   for v in sample["checkout"])
            or sample["outcome"] == "ok" and any(sample[k] for k in ("label", "overload", "retryable", "message"))
            or sample["outcome"] == "cleared" and not sample["cleared"]):
        raise ValueError("invalid pre-write observation")


def summarize(records, tasks, observed, published):
    result = deadline_samples.compare(records, tasks, observed, published, model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete pre-write checks")
    return result
