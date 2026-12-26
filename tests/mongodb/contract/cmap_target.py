"""Execute CMAP schedules on the pinned Python pool, one private server at a time."""

from concurrent.futures import ThreadPoolExecutor
import math
import threading
import time

from mongo80 import cmap_scripts as model
from mongo80.terms import same_pattern
import deadline_samples
import pool_target
import sources
import timeout_stream_target


def listener(endpoint):
    from pymongo import monitoring

    class Capture(monitoring.ConnectionPoolListener):
        def __init__(self):
            self.signal = threading.Condition()
            self.records = []
            self.addresses = True

        def record(self, key, event):
            row = {"type": "Connection" + key, "address": "%s:%d" % event.address}
            for name, field in (("options", "options"), ("reason", "reason"), ("duration", "duration"),
                                ("connection_id", "connectionId"), ("interrupt_connections", "interruptInUseConnections")):
                value = getattr(event, name, None)
                if value is not None:
                    row[field] = value
            with self.signal:
                self.addresses &= event.address == endpoint
                self.records.append(row)
                self.signal.notify_all()

        def wait(self, op):
            with self.signal:
                def enough():
                    return sum(v["type"] == op["event"] for v in self.records) >= op["count"]
                if not self.signal.wait_for(enough, op.get("timeout", 5000) / 1000):
                    raise TimeoutError("event wait for " + op["event"])

        def pool_created(self, event):
            self.record("PoolCreated", event)

        def pool_ready(self, event):
            self.record("PoolReady", event)

        def pool_cleared(self, event):
            self.record("PoolCleared", event)

        def pool_closed(self, event):
            self.record("PoolClosed", event)

        def connection_created(self, event):
            self.record("Created", event)

        def connection_ready(self, event):
            self.record("Ready", event)

        def connection_closed(self, event):
            self.record("Closed", event)

        def connection_check_out_started(self, event):
            self.record("CheckOutStarted", event)

        def connection_check_out_failed(self, event):
            self.record("CheckOutFailed", event)

        def connection_checked_out(self, event):
            self.record("CheckedOut", event)

        def connection_checked_in(self, event):
            self.record("CheckedIn", event)

    return Capture()


def configuration(events, opts):
    from pymongo import monitoring
    from pymongo.pool_options import PoolOptions
    values = {"event_listeners": monitoring._EventListeners([events]), "connect_timeout": 12, "socket_timeout": 12}
    for key, field in (("maxPoolSize", "max_pool_size"), ("minPoolSize", "min_pool_size"),
                       ("maxConnecting", "max_connecting"), ("appName", "appname"),
                       ("maxIdleTimeMS", "max_idle_time_seconds"), ("waitQueueTimeoutMS", "wait_queue_timeout")):
        if key in opts:
            values[field] = opts[key] / 1000 if key.endswith("MS") else opts[key]
    return PoolOptions(**values)


def population_topology(endpoint, options):
    from pymongo.pool_options import PoolOptions
    from pymongo.synchronous.pool import Pool
    from pymongo.synchronous.settings import TopologySettings
    from pymongo.synchronous.topology import Topology

    class DedicatedMonitor(Pool):
        def __init__(self, addr, opts, is_sdam=False, client_id=None):
            # Scope the fixture's fail point to the population connection.
            # The real discovery handshake uses a separate monitor identity.
            if is_sdam:
                opts = PoolOptions(connect_timeout=5, socket_timeout=5, appname="cmap-monitor", pause_enabled=False)
            super().__init__(addr, opts, is_sdam=is_sdam, client_id=client_id)

    return Topology(TopologySettings(seeds=[endpoint], pool_options=options, pool_class=DedicatedMonitor,
                                     direct_connection=True, heartbeat_frequency=60))


def projection(records, req):
    return [v for v in records if v["type"] not in req["ignore"]][:req["prefix"]]


def execute(port, req):
    from pymongo.errors import PyMongoError
    endpoint = ("127.0.0.1", port)
    events = listener(endpoint)
    options = req["options"]
    from pymongo.synchronous.pool import Pool
    config = configuration(events, options)
    topology = population_topology(endpoint, config) if req["case"] == "create_min_size_error" else None
    pool = None if topology else Pool(endpoint, config)
    workers, pending, loans = {}, {}, {}
    done = threading.Event()
    lanes = [None] * len(req["operations"])
    main = threading.get_ident()
    identities = {}
    background = []
    interval = options.get("backgroundThreadIntervalMS", 50)

    def maintenance():
        while not done.wait(interval / 1000):
            try:
                if topology:
                    topology.update_pool()
                else:
                    pool.remove_stale_sockets(pool.gen.get_overall())
                background.append("run")
            except PyMongoError as exc:
                background.append(type(exc).__name__)
                return

    def run(index, op):
        lane = op.get("thread", "main")
        with events.signal:
            identities.setdefault(lane, threading.get_ident())
            lanes[index] = lane if identities[lane] == threading.get_ident() else "changed"
        name = op["name"]
        if name == "checkOut":
            checkout = pool.checkout()
            checkout.__enter__()
            with events.signal:
                loans[op.get("label", index)] = checkout
        elif name == "checkIn":
            with events.signal:
                checkout = loans.pop(op["connection"])
            checkout.__exit__(None, None, None)
        elif name == "ready":
            if topology:
                topology.open()
                events.wait({"event": "ConnectionPoolReady", "count": 1})
            else:
                pool.ready()
        elif name == "close":
            pool.close()
        elif name == "clear":
            pool.reset(interrupt_connections=op.get("interruptInUseConnections", False))
        elif name == "wait":
            time.sleep(op["ms"] / 1000)
        elif name == "start":
            target = op["target"]
            workers[target] = ThreadPoolExecutor(max_workers=1, thread_name_prefix=target)
            pending[target] = []
        elif name == "waitForThread":
            for future in pending[op["target"]]:
                future.result(timeout=15)
        elif name == "waitForEvent":
            events.wait(op)
        else:
            raise ValueError("unregistered CMAP operation")

    error = None
    with ThreadPoolExecutor(max_workers=1, thread_name_prefix="maintenance") as timer:
        job = timer.submit(maintenance) if interval > 0 else None
        try:
            for index, op in enumerate(req["operations"]):
                if "thread" in op:
                    target = op["thread"]
                    pending[target].append(workers[target].submit(run, index, op))
                else:
                    run(index, op)
        except (PyMongoError, TimeoutError) as exc:
            error = {"type": type(exc).__name__.lstrip("_"), "message": str(exc)}
        finally:
            # Events caused by runner teardown do not count toward the source prefix.
            with events.signal:
                records = list(events.records)
                correct = events.addresses
            done.set()
            (topology or pool).close()
            for worker in workers.values():
                worker.shutdown()
            for checkout in loans.values():
                checkout.__exit__(None, None, None)
            if job:
                job.result()
    scheduled = (identities.get("main") == main and len(set(identities.values())) == len(identities)
                 and all(k in identities for k in workers))
    return {"lanes": lanes, "scheduled": scheduled, "addresses": correct, "maintenance": background,
            "records": records, "events": projection(records, req), "error": error}


def observe(ports, req):
    if (type(ports) is not tuple or len(ports) != 1 or type(ports[0]) is not int or not 0 < ports[0] < 65536
            or not any(same_pattern(req, p.steps[0].request)
                       for p in model.histories(sources.rows("cmap_scripts")))):
        raise ValueError("unknown CMAP program")
    port = ports[0]
    if not req["integration"]:
        return {**execute(port, req), "faults": 0}
    from pymongo import MongoClient
    with MongoClient("127.0.0.1", port, directConnection=True) as internal:
        gate = pool_target.Control(internal, req)
        gate.enable(True)
        try:
            sample = execute(port, req)
        finally:
            gate.enable(False)
        return {**sample, "faults": timeout_stream_target.entries(gate)}


def validate(step, sample, compared):
    fields = {"lanes", "scheduled", "addresses", "maintenance", "records", "events", "error", "faults"}
    if (type(sample) is not dict or set(sample) != fields or type(sample["scheduled"]) is not bool
            or type(sample["addresses"]) is not bool or type(sample["faults"]) is not int or sample["faults"] < 0
            or any(type(sample[k]) is not list for k in ("lanes", "maintenance", "records", "events"))
            or len(sample["lanes"]) != len(step.request["operations"])
            or any(v is not None and type(v) is not str for v in sample["lanes"])
            or any(type(v) is not str for v in sample["maintenance"])
            or step.request["options"].get("backgroundThreadIntervalMS", 50) < 0 and sample["maintenance"]):
        raise ValueError("invalid CMAP schedule")
    err = sample["error"]
    if err is not None and (type(err) is not dict or set(err) != {"type", "message"}
                            or any(type(v) is not str for v in err.values())):
        raise ValueError("invalid CMAP error")
    for item in sample["records"]:
        if (type(item) is not dict or item.get("type") not in model.EVENTS or type(item.get("address")) is not str
                or set(item) - {"type", "address", "duration", "options", "connectionId", "reason",
                                "interruptInUseConnections"}
                or "duration" in item and (type(item["duration"]) not in (int, float)
                                           or not math.isfinite(item["duration"]))):
            raise ValueError("invalid CMAP event")
    if not same_pattern(projection(sample["records"], step.request), sample["events"]):
        raise ValueError("incorrect CMAP projection")
    if sample["addresses"] and len({v["address"] for v in sample["records"]}) > 1:
        raise ValueError("inconsistent CMAP endpoint")
    if err is None:
        for op in step.request["operations"]:
            if (op["name"] == "waitForEvent" and
                    sum(r["type"] == op["event"] for r in sample["records"]) < op["count"]):
                raise ValueError("unsatisfied CMAP barrier")
    if (step.request["case"] in ("create_min_size", "clear_min_size", "create_min_size_error")
            and err is None and not sample["maintenance"]):
        raise ValueError("missing pool maintenance")


def summarize(records, tasks, observed, published):
    result = deadline_samples.compare(records, tasks, observed, published, model.SUITE, validate)
    if len(result) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("missing CMAP observation")
    return result
