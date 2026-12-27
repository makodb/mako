"""Collect the pinned observer's public JSON debug logs and CMAP identifiers."""

from contextlib import contextmanager
import json
import logging
import os
import threading

from mongo80 import pool_supplement, replica, server_faults
from mongo80.terms import Violation

# The named Python loggers are process-wide. Only one supplemental
# subscription may change their level and document limit at a time.
SUBSCRIPTION = threading.Lock()
LIMIT = "MONGODB_LOG_MAX_DOCUMENT_LENGTH"


class Journal(logging.Handler):
    def __init__(self, component):
        super().__init__()
        self.owner = "clientId" if component == "command" else "topologyId"
        self.records = []

    def emit(self, record):
        if record.levelno == logging.DEBUG:
            self.records.append(record.getMessage())

    def messages(self, topology, req):
        self.acquire()
        try:
            snapshot = self.records.copy()
        finally:
            self.release()
        rows = []
        for line in snapshot:
            row = json.loads(line)
            # Other clients, including the setup client and parallel
            # deployments, can be active while this listener is installed.
            if row.get(self.owner) != {"$oid": topology}:
                continue
            if row["message"] in req.get("ignore", ()):
                continue
            if "reply" in row and req["component"] == "topology":
                row["reply"] = json.loads(row["reply"])
            rows.append(row)
            if len(rows) == req.get("prefix"):
                break
        return rows


@contextmanager
def capture(component):
    with SUBSCRIPTION:
        logger = logging.getLogger("pymongo." + component)
        old = logger.level, logger.propagate, os.environ.get(LIMIT)
        journal = Journal(component)
        try:
            os.environ[LIMIT] = "16384"
            logger.addHandler(journal)
            logger.propagate = False
            logger.setLevel(logging.DEBUG)
            yield journal
        finally:
            logger.setLevel(old[0])
            logger.propagate = old[1]
            logger.removeHandler(journal)
            journal.close()
            if old[2] is None:
                os.environ.pop(LIMIT, None)
            else:
                os.environ[LIMIT] = old[2]


def observer(log):
    from pymongo import monitoring

    class Topology(monitoring.TopologyListener):
        def opened(self, event):
            with log.changed:
                log.topology.append(str(event.topology_id))
                log.changed.notify_all()

        def description_changed(self, event):
            pass

        closed = description_changed

    class Beats(monitoring.ServerHeartbeatListener):
        def started(self, event):
            pass

        def record(self, phase):
            with log.changed:
                log.beats.append(phase)
                log.changed.notify_all()

        def succeeded(self, event):
            self.record("succeeded")

        def failed(self, event):
            self.record("failed")

    log.topology, log.beats = [], []
    return [Topology(), Beats()]


def command(client, req, log):
    from pymongo.errors import OperationFailure
    db = client[req["database"]]
    status = "success"
    try:
        if "command" in req:
            db.command(dict(req["command"]))
        else:
            list(db[req["collection"]].find(req["filter"]))
    except OperationFailure as error:
        if not error.details or error.details.get("ok") != 0:
            raise
        status = "serverError"
    return {"checkouts": [e[pool_supplement.TAKE]["id"] for e in log.events(pool_supplement.TAKE)],
            "status": status}


def measure(ports, profile, req, log, controller):
    from pymongo import MongoClient
    import pool_target
    callbacks = observer(log)
    options = {"serverSelectionTimeoutMS": 10000, **req.get("options", {})}
    if profile in (replica.VOTERS, server_faults.PROFILE):
        options["replicaSet"] = replica.SET_NAME
    is_command = req["component"] == "command"
    if is_command:
        callbacks.extend(pool_target.listeners(log))
    if "install" in req:
        controller.enable(True)
    try:
        with capture(req["component"]) as journal:
            seeds = [f"localhost:{port}" for port in ports]
            with MongoClient(seeds, connect=True, event_listeners=callbacks, **options) as client:
                log.wait(lambda: log.topology, "topology opening")
                if is_command:
                    result = command(client, req, log)
                    # End the command window before client teardown.
                    result["messages"] = journal.messages(log.topology[0], req)
                else:
                    log.wait(lambda: log.beats.count(req["phase"]) >= req["count"], "heartbeat callback")
                    result = {"observed": True}
            if len(log.topology) != 1:
                raise Violation("expected one observed topology")
            if not is_command:
                # All monitor threads have stopped. The terminal log can
                # be written after the public heartbeat callback returns.
                result["messages"] = journal.messages(log.topology[0], req)
    finally:
        if "install" in controller.results:
            controller.enable(False)
    return {**controller.results, **result}


def observe(ports, plan, log):
    from pymongo import MongoClient
    import pool_target
    req = plan.steps[0].request
    with MongoClient("127.0.0.1", ports[0], directConnection=True, connect=False,
                     serverSelectionTimeoutMS=5000) as setup:
        if "initial" in req:
            coll = setup[req["database"]][req["collection"]]
            if not coll.insert_many([dict(d) for d in req["initial"]]).acknowledged:
                raise Violation("unacknowledged log setup")
        return measure(ports, plan.profile, req, log, pool_target.Control(setup, req, log))
