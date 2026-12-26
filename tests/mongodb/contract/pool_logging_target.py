"""Collect connection log records from one pinned PyMongo client."""

from concurrent.futures import ThreadPoolExecutor
import json
import logging
import math
import threading
import time

from mongo80 import pool_logging as model
from mongo80.terms import same_pattern
import deadline_samples
import pool_target
import timeout_stream_target


class Capture(logging.Handler):
    def __init__(self, port):
        super().__init__()
        self.port = port
        self.rows = []

    def emit(self, record):
        doc = json.loads(record.getMessage())
        row = {"message": doc.get("message"),
               "debug": record.levelno == logging.DEBUG and record.name == "pymongo.connection",
               "endpoint": doc.get("serverHost") == "127.0.0.1" and doc.get("serverPort") == self.port}
        for key in (*model.KEYS, "driverConnectionId", "durationMS", "reason", "serviceId"):
            if key in doc:
                row[key] = doc[key]
        if "error" in doc:
            row["hasError"] = bool(doc["error"])
        self.rows.append(row)


def operation(client):
    from pymongo.errors import ConnectionFailure, NotPrimaryError, WaitQueueTimeoutError
    try:
        return "ok" if client["log_pool"]["empty"].find_one({"never": True}) is None else "other"
    except WaitQueueTimeoutError:
        return "timeout"
    except NotPrimaryError as exc:
        return "shutdown" if (exc.details or {}).get("code") == 91 else "other"
    except ConnectionFailure:
        return "network"


def collect(port, req):
    from pymongo import MongoClient, monitoring
    occupied = threading.Event()
    release = threading.Event()
    abandoned = threading.Event()

    commands = []

    class Hold(monitoring.CommandListener):
        def started(self, event):
            commands.append(event.command_name)
            if wait and event.command_name == "find" and not occupied.is_set():
                occupied.set()
                if not release.wait(8):
                    abandoned.set()

        def succeeded(self, event):
            pass

        def failed(self, event):
            pass

    wait = req["mode"] == "timeout"
    capture = Capture(port)
    logger = logging.getLogger("pymongo.connection")
    old = logger.level, logger.propagate
    logger.addHandler(capture)
    logger.propagate = False
    logger.setLevel(req["level"])
    try:
        from pymongo.errors import ConfigurationError
        try:
            candidate = MongoClient("127.0.0.1", port, directConnection=True, retryReads=False,
                                    serverSelectionTimeoutMS=4000, event_listeners=[Hold()], **req["options"])
        except (ConfigurationError, TypeError, ValueError):
            return {"outcomes": ["invalid"], "commands": commands, "messages": capture.rows}
        with candidate as client:
            if wait:
                with ThreadPoolExecutor(max_workers=1) as pool:
                    holder = pool.submit(operation, client)
                    try:
                        if not occupied.wait(5):
                            raise ValueError("holder did not start")
                        second = operation(client)
                    finally:
                        release.set()
                    outcomes = [holder.result(), second]
                    if abandoned.is_set():
                        raise ValueError("holder released early")
            else:
                outcomes = [operation(client)]
                if "install" not in req:
                    if req["pauseMS"]:
                        time.sleep(req["pauseMS"] / 1000)
                    outcomes.append(operation(client))
    finally:
        logger.removeHandler(capture)
        logger.setLevel(old[0])
        logger.propagate = old[1]
        capture.close()
    return {"outcomes": outcomes, "commands": commands, "messages": capture.rows}


def observe(ports, req):
    if (type(ports) is not tuple or len(ports) != 1 or type(ports[0]) is not int or not 0 < ports[0] < 65536
            or not any(same_pattern(req, p.steps[0].request) for p in model.histories())):
        raise ValueError("unregistered pool log observation")
    port = ports[0]
    if "install" not in req:
        return {**collect(port, req), "faults": 0}
    from pymongo import MongoClient
    with MongoClient("127.0.0.1", port, directConnection=True) as setup:
        control = pool_target.Control(setup, req)
        control.enable(True)
        try:
            result = collect(port, req)
        finally:
            control.enable(False)
        return {**result, "faults": timeout_stream_target.entries(control)}


def validate(step, sample, compared):
    if (type(sample) is not dict or set(sample) != {"outcomes", "commands", "messages", "faults"}
            or type(sample["faults"]) is not int or sample["faults"] < 0
            or type(sample["outcomes"]) is not list or type(sample["messages"]) is not list
            or type(sample["commands"]) is not list or any(type(v) is not str for v in sample["commands"])
            or any(v not in ("ok", "other", "invalid", "shutdown", "timeout", "network") for v in sample["outcomes"])):
        raise ValueError("invalid pool log observation")
    for row in sample["messages"]:
        nums = {"driverConnectionId", "durationMS", *model.KEYS}
        if (type(row) is not dict or set(row) - nums - {"message", "endpoint", "debug", "reason", "hasError", "serviceId"}
                or type(row.get("message")) is not str
                or any(type(row.get(key)) is not bool for key in ("debug", "endpoint"))
                or "hasError" in row and type(row["hasError"]) is not bool
                or any(type(row[key]) is not str for key in ("serviceId", "reason") if key in row)
                or any(type(row[k]) not in (int, float) or not math.isfinite(row[k]) for k in nums & row.keys())):
            raise ValueError("invalid pool log fields")


def summarize(records, tasks, observed, published):
    result = deadline_samples.compare(records, tasks, observed, published, model.SUITE, validate)
    if len(result) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete pool log selection")
    return result
