"""Measure logical disposal without ever touching a destroyed C session pointer."""

from mongo80 import logical_end as model
from mongo80.terms import same_pattern
import deadline_samples
import node_observer
import pool_target
import timeout_stream_target


def python(port, state):
    from pymongo import MongoClient, monitoring
    from pymongo.errors import InvalidOperation, PyMongoError

    sample = {"events": [], "errors": [], "ended": []}
    ids = {}
    phase = None

    class Listener(monitoring.CommandListener):
        def started(self, event):
            if phase is None:
                return
            doc = event.command
            ok = (event.database_name == model.DB and doc[event.command_name] == model.COLLECTION
                  or event.database_name == "admin" and event.command_name in ("abortTransaction", "commitTransaction"))
            sample["events"].append(phase + "." + (event.command_name if ok else "other"))
            ids.setdefault(phase, []).append(doc.get("lsid"))

        def succeeded(self, event):
            pass

        def failed(self, event):
            if phase is not None:
                sample["errors"].append(event.failure.get("code"))

    def classify(fn):
        try:
            fn()
            return "accepted"
        except InvalidOperation as exc:
            return "ended" if "session" in str(exc).lower() and "end" in str(exc).lower() else "other"
        except PyMongoError:
            return "other"

    with MongoClient("127.0.0.1", port, directConnection=True, serverSelectionTimeoutMS=5000,
                     event_listeners=[Listener()]) as client:
        coll = client[model.DB][model.COLLECTION]
        doc = {"_id": 7}
        expected = doc if state == "commit" else None
        old = client.start_session()
        phase = "before"
        sample["owner"] = old.client is client
        sample["before"] = not old.has_ended
        if state == "read":
            sample["before"] &= coll.find_one(doc, session=old) is None
        if state in model.WRITERS or state == "starting":
            old.start_transaction()
        if state in model.WRITERS:
            sample["before"] &= coll.insert_one(doc, session=old).inserted_id == 7
        if state == "commit":
            old.commit_transaction()
        if state == "abort":
            old.abort_transaction()
        phase = "first"
        old.end_session()
        sample["ended"].append(old.has_ended)
        with client.start_session() as a, client.start_session() as b:
            phase = "a"
            valid = coll.find_one(doc, session=a) == expected
            for phase in ("second", "third"):
                old.end_session()
                sample["ended"].append(old.has_ended)
            phase = "expired"
            sample["read"] = classify(lambda: coll.find_one(doc, session=old))
            sample["write"] = classify(lambda: coll.insert_one({"_id": 8}, session=old))
            phase = "b"
            valid &= coll.find_one(doc, session=b) == expected
            phase = "again"
            valid &= coll.find_one(doc, session=a) == expected
            sample["outside"] = valid
            sample["distinct"] = a.session_id != b.session_id
            previous = ids.get("before", []) + ids.get("first", [])
            sample["identity"] = (ids.get("a") == ids.get("again") == [a.session_id]
                                  and ids.get("b") == [b.session_id]
                                  and all(i and i == previous[0] for i in previous))
            phase = None
    return sample


def observe(ports, req, node):
    if (type(ports) is not tuple or len(ports) != 1 or type(ports[0]) is not int or not 0 < ports[0] < 65536
            or not any(same_pattern(req, p.steps[0].request) for p in model.histories())):
        raise ValueError("unregistered session disposal")
    from pymongo import MongoClient
    with MongoClient("127.0.0.1", ports[0], directConnection=True, serverSelectionTimeoutMS=6000) as setup:
        coll = setup[model.DB].create_collection(model.COLLECTION)
        gate = pool_target.Control(setup, req) if "install" in req else None
        if gate:
            gate.enable(True)
        try:
            sample = (node_observer.execute(node, ports, req) if req["observer"] == "node"
                      else python(ports[0], req["state"]))
        finally:
            if gate:
                gate.enable(False)
        if gate:
            sample["faults"] = timeout_stream_target.entries(gate)
        data = list(coll.find())
        sample["visible"] = True if data == [{"_id": 7}] else "other" if data else False
        return sample


def validate(step, sample, compared):
    flags = {"owner", "before", "outside", "identity", "distinct"}
    keys = {"read", "write", "events", "errors", "ended", "visible"} | flags
    if "install" in step.request:
        keys.add("faults")
    phases = ("before", "first", "a", "second", "third", "expired", "b", "again")
    commands = ("find", "insert", "abortTransaction", "commitTransaction", "other")
    if (type(sample) is not dict or set(sample) != keys or any(type(sample[k]) is not bool for k in flags)
            or type(sample["ended"]) is not list or any(type(x) is not bool for x in sample["ended"])
            or any(sample[k] not in ("accepted", "ended", "other") for k in ("read", "write"))
            or type(sample["visible"]) is not bool and sample["visible"] != "other"
            or "faults" in sample and (type(sample["faults"]) is not int or sample["faults"] < 0)
            or type(sample["errors"]) is not list or any(type(x) is not int for x in sample["errors"])
            or type(sample["events"]) is not list or any(
                s not in {p + "." + c for p in phases for c in commands} for s in sample["events"])):
        raise ValueError("invalid logical disposal sample")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete disposal observations")
    return result
