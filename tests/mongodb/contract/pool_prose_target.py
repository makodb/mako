"""Public client properties and CMAP callbacks for the three prose histories."""

from urllib.parse import urlencode

from mongo80 import pool_prose, replica
from mongo80.terms import Violation
import pool_relay


def listener(checkout, created):
    from pymongo import monitoring

    class Events(monitoring.ConnectionPoolListener):
        def pool_created(self, event):
            created.append((event.address, dict(event.options)))

        def connection_check_out_started(self, event):
            checkout.append("started")

        def connection_checked_out(self, event):
            checkout.append({"out": event.connection_id})

        def connection_checked_in(self, event):
            checkout.append({"in": event.connection_id})

        def connection_check_out_failed(self, event):
            checkout.append({"failed": event.reason})

        def pool_closed(self, event):
            pass

        pool_ready = pool_cleared = pool_closed
        connection_created = connection_closed = connection_ready = pool_closed

    return Events()


def options(ports, req):
    from pymongo import MongoClient

    members = [("localhost", p) for p in ports]
    seeds = ",".join(f"{host}:{port}" for host, port in members)
    uri = "mongodb://" + seeds + "/"
    settings = req["options"]
    if req["mode"] == "uri":
        uri += "?" + urlencode(settings)
        settings = {}
    checkout, created = [], []
    with MongoClient(uri, **settings, replicaSet=replica.SET_NAME, connect=False,
                     event_listeners=[listener(checkout, created)], serverSelectionTimeoutMS=15000) as client:
        pool = client.options.pool_options
        values = {"maxPoolSize": pool.max_pool_size, "minPoolSize": pool.min_pool_size,
                  "maxIdleTimeMS": pool.max_idle_time_seconds * 1000,
                  "maxConnecting": pool.max_connecting, "waitQueueTimeoutMS": pool.wait_queue_timeout * 1000}
        reply = client.admin.command(req["ping"])
        # Client shutdown can check out a connection for endSessions.
        during_ping = list(checkout)
    if any(address not in members for address, _ in created):
        raise Violation("pool outside the private replica set")
    pools = [{"member": members.index(address), "options": opts} for address, opts in created]
    return {"client": values, "pools": sorted(pools, key=lambda p: p["member"]),
            "ping": reply.get("ok") == 1, "checkout": during_ping}


def observe(ports, plan):
    from pymongo import MongoClient
    from pymongo.errors import ConnectionFailure

    step, = plan.steps
    req = step.request
    if step.rules == (pool_prose.OPTIONS, pool_prose.SUBSCRIBE):
        return options(ports, req)
    checkout = []
    failed = False
    with pool_relay.relay(ports[0], plan) as (port, schedule):
        with MongoClient("127.0.0.1", port, **req["options"], directConnection=True, connect=False,
                         event_listeners=[listener(checkout, [])], serverSelectionTimeoutMS=5000) as client:
            try:
                client.admin.command(req["ping"])
            except ConnectionFailure:
                failed = True
    return {"networkError": failed, "checkout": checkout, "sent": schedule.started.is_set(),
            "skipped": schedule.skipped, "applied": schedule.applied}
