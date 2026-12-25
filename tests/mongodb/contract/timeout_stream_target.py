"""Run blocking iterations and observe the next resume on the same stream."""

import time

from mongo80 import timeout_streams as model
from mongo80.terms import Violation, check, same_pattern
import pool_target


def listener(req):
    from pymongo import monitoring

    class Commands(monitoring.CommandListener):
        def __init__(self):
            self.commands = []
            self.opened = False

        def started(self, event):
            name = event.command_name
            if name in ("aggregate", "getMore"):
                coll = event.command.get("collection" if name == "getMore" else name)
                local = event.database_name == req["database"] and coll == req["collection"]
                self.commands.append(name if local else "other")

        def succeeded(self, event):
            if event.command_name == "aggregate":
                self.opened = bool(event.reply.get("cursor", {}).get("id"))

        def failed(self, event):
            pass

    return Commands()


def entries(control):
    before, after = control.results["install"], control.results["off"]
    if before.get("ok") != 1 or after.get("ok") != 1:
        raise Violation("stream delay was not installed or removed")
    return int(after["count"]) - int(before["count"])


def iteration(internal, client, events, req, control):
    from pymongo.errors import ConfigurationError, PyMongoError

    collection = client[req["database"]][req["collection"]]
    if "maxAwaitTimeMS" in req:
        invalid = False
        try:
            with collection.watch(max_await_time_ms=req["maxAwaitTimeMS"]):
                pass
        except (ValueError, ConfigurationError):
            invalid = True
        return {"invalid": invalid, "commands": events.commands}

    with collection.watch() as stream:
        opened, nonzero = stream.alive, events.opened
        timed_out = False
        start = time.monotonic_ns()
        try:
            stream.next()
        except PyMongoError as error:
            timed_out = error.timeout
        elapsed = (time.monotonic_ns() - start + 999) // 1000
        control.enable(False)
        sample = {"opened": opened, "nonzero": nonzero, "commands": list(events.commands),
                  "timeout": timed_out, "elapsedUS": elapsed, "faults": entries(control)}
        if "second" in req:
            second = pool_target.Control(internal, {**req, "install": req["second"]})
            second.enable(True)
            try:
                sample["alive"] = stream.alive
                events.commands.clear()
                code = None
                try:
                    stream.next()
                except StopIteration:
                    pass
                except PyMongoError as error:
                    code = getattr(error, "code", None)
            finally:
                second.enable(False)
            sample.update(code=code, resumed=list(events.commands), resumeFaults=entries(second))
        return sample


def observe(ports, req):
    if (type(ports) is not tuple or len(ports) not in (1, 2)
            or any(type(p) is not int or not 0 < p < 65536 for p in ports)
            or not any(same_pattern(req, p.steps[0].request) for p in model.histories())):
        raise ValueError("unreviewed change stream deadline")
    from pymongo import MongoClient

    options = {**req["options"], "directConnection": len(ports) == 1, "serverSelectionTimeoutMS": 6000}
    events = listener(req)
    with MongoClient("127.0.0.1", ports[0], event_listeners=[listener(req)], **options) as internal:
        internal[req["database"]].drop_collection(req["collection"])
        control = pool_target.Control(internal, req)
        if "install" in req:
            control.enable(True)
        try:
            with MongoClient("127.0.0.1", ports[0], event_listeners=[events],
                             timeoutMS=req["timeoutMS"], **options) as client:
                return iteration(internal, client, events, req, control)
        finally:
            if list(control.results) == ["install"]:
                control.enable(False)


def summarize(records, tasks, observed):
    plans = {p.name: p for p in tasks if getattr(p, "suite", None) == model.SUITE}
    passed = {name for name, _, _ in observed if name in plans}
    seen = set()
    for row in records:
        if (type(row) is not dict or set(row) != {"history", "sample"} or row["history"] not in plans
                or row["history"] in seen):
            raise ValueError("unexpected stream deadline observation")
        name = row["history"]
        seen.add(name)
        data, step = row["sample"], plans[name].steps[0]
        keys = {"invalid", "commands"} if "maxAwaitTimeMS" in step.request else set(step.expect)
        if (type(data) is not dict or set(data) != keys
                or any(type(data[k]) is not bool for k in keys & {"invalid", "alive", "nonzero", "opened", "timeout"})
                or any(type(data[k]) is not int or data[k] < 0 for k in keys & {"elapsedUS", "faults", "resumeFaults"})
                or data.get("code") is not None and type(data["code"]) is not int
                or any(type(data[k]) is not list or any(c not in ("aggregate", "getMore", "other") for c in data[k])
                       for k in keys & {"commands", "resumed"})):
            raise ValueError("invalid stream deadline sample")
        try:
            check(plans[name].steps[0].expect, row["sample"], {})
            matched = True
        except Violation:
            matched = False
        if matched != (name in passed):
            raise ValueError("stream deadline observation disagrees with verdict")
    if passed - seen:
        raise ValueError("missing stream deadline observation")
    return records
