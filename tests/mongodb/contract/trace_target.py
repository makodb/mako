"""Run one closed driver operation and observe only trace relationships."""

import secrets
import socket

from mongo80 import trace_cursors, trace_errors, trace_fields, trace_prose as model, trace_samples, trace_tree
from mongo80.terms import same_pattern
import java_observer
import pool_target
import timeout_stream_target


def observe(port, req, java):
    if (java is None or type(port) is not int or not 0 < port < 65536
            or not any(same_pattern(req, p.steps[0].request)
                       for p in (*model.histories(), *trace_fields.histories(), *trace_tree.histories(),
                                 *trace_errors.histories(), *trace_cursors.histories()))):
        raise ValueError("unregistered tracing program")
    from pymongo import MongoClient
    action = req["action"]
    with MongoClient("127.0.0.1", port, directConnection=True, serverSelectionTimeoutMS=6000) as admin:
        db, coll = admin[req["database"]], req["collection"]
        if "documents" in req:
            db[coll].insert_many([dict(d) for d in req["documents"]])
        elif action == "transaction":
            db.create_collection(coll)
        if action == "checkout":
            password = secrets.token_urlsafe(32)
            admin.admin.command({"createUser": model.APP, "pwd": password, "roles": [{"db": db.name, "role": "read"}],
                                 "mechanisms": ["SCRAM-SHA-256"]})
            req = {**req, "secret": password}
        if action == "error_sensitive":
            # The observer sees only a customData update on an unprivileged
            # disposable account. The password never enters its input.
            db.command({"createUser": req["account"], "pwd": secrets.token_urlsafe(32), "roles": []})
        if action == "tree":
            import trace_match
            policy = req["observeTracingMessages"]
            java_req = {k: v for k, v in req.items() if k not in ("checks", "observeTracingMessages", "client")}
            if "enableCommandPayload" in policy:
                java_req["payload"] = policy["enableCommandPayload"]
            raw = java_observer.execute(java, port, java_req, req["environment"])
            return trace_match.snapshot(raw, req["client"], req["checks"])
        if action == "selection":
            # A reserved, non-listening endpoint avoids DNS and port reuse.
            with socket.socket() as unavailable:
                unavailable.bind(("127.0.0.1", 0))
                raw = java_observer.execute(java, unavailable.getsockname()[1], req, req["environment"])
        elif "install" in req:
            control = pool_target.Control(admin, req)
            control.enable(True)
            try:
                raw = java_observer.execute(java, port, req, req["environment"])
            finally:
                control.enable(False)
        else:
            raw = java_observer.execute(java, port, req, req["environment"])
        if action.startswith("cursor_"):
            sample = trace_cursors.measure(action.removeprefix("cursor_"), raw)
        elif action.startswith("error_"):
            sample = trace_errors.measure(action.removeprefix("error_"), raw)
            if action == "error_sensitive":
                users = db.command({"usersInfo": req["account"]})["users"]
                sample["stored"] = len(users) == 1 and users[0].get("customData") == {"note": req["marker"]}
        else:
            reader = trace_fields if req["case"] == 20 else trace_samples
            sample = reader.measure(action, raw)
        if "install" in req:
            sample["faults"] = timeout_stream_target.entries(control)
        if action in ("insert", "monitor", "transaction"):
            sample["stored"] = list(db[coll].find({}))
        return sample
