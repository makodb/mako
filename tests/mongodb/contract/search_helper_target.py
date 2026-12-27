"""Compare actual search management commands without contacting a search service."""

from mongo80 import search_helpers as model
from mongo80.terms import same_pattern
import deadline_samples
import node_observer
import pool_target
import timeout_stream_target


def python(port, req):
    from pymongo import MongoClient, monitoring
    from pymongo.errors import OperationFailure, PyMongoError
    from pymongo.operations import SearchIndexModel
    from pymongo.read_concern import ReadConcern
    from pymongo.write_concern import WriteConcern

    sample = {"events": [], "outcomes": [], "failures": [], "code": [], "succeeded": []}

    class Listener(monitoring.CommandListener):
        def started(self, event):
            if event.command_name != "endSessions":
                command = {k: v for k, v in event.command.items() if k not in ("$db", "lsid", "$clusterTime",
                                                                              "$readPreference")}
                sample["events"].append({"database": event.database_name, "command": command})

        def succeeded(self, event):
            if event.command_name != "endSessions":
                sample["succeeded"].append([int(event.reply["ok"]), event.reply.get("code")])

        def failed(self, event):
            if event.command_name != "endSessions":
                sample["failures"].append(event.failure.get("code"))

    with MongoClient("127.0.0.1", port, directConnection=True, serverSelectionTimeoutMS=5000,
                     event_listeners=[Listener()], retryReads=False) as client:
        coll = client[model.DB].get_collection(model.COLLECTION, read_concern=ReadConcern(req["readConcern"]),
                                                write_concern=WriteConcern(w=req["writeConcern"]))
        sample["configured"] = (coll.read_concern.level == "majority" and
                                coll.write_concern.document.get("w") == "majority")
        method, name = req["method"], req["name"]

        def invoke():
            if method == "create":
                return coll.create_search_index(SearchIndexModel(req["definition"], name=name))
            if method == "many":
                return coll.create_search_indexes([SearchIndexModel(req["definition"], name=n)
                                                   for n in (name, "alt")])
            if method == "update":
                return coll.update_search_index(name, req["definition"])
            if method in ("drop", "drop_missing"):
                return coll.drop_search_index(name)
            return list(coll.list_search_indexes(name=None if method == "all" else name, **req["options"]))

        for _ in range(req["install"]["mode"]["times"]):
            try:
                value = invoke()
                result = "suppressed" if value is None or value == [] else "other"
                code = None
            except OperationFailure as exc:
                result, code = "server", exc.code
            except PyMongoError:
                result, code = "other", None
            sample["outcomes"].append(result)
            sample["code"].append(code)
    return sample


def observe(ports, req, node):
    if (type(ports) is not tuple or len(ports) != 1 or type(ports[0]) is not int or not 0 < ports[0] < 65536
            or not any(same_pattern(req, p.steps[0].request) for p in model.histories())):
        raise ValueError("unregistered search helper")
    from pymongo import MongoClient
    with MongoClient("127.0.0.1", ports[0], directConnection=True, serverSelectionTimeoutMS=6000) as setup:
        setup[model.DB].create_collection(model.COLLECTION)
        gate = pool_target.Control(setup, req)
        gate.enable(True)
        try:
            sample = (node_observer.execute(node, ports, req) if req["observer"] == "node"
                      else python(ports[0], req))
        finally:
            gate.enable(False)
        return {**sample, "faults": timeout_stream_target.entries(gate)}


def validate(step, sample, compared):
    lists = {"code", "outcomes", "failures", "events", "succeeded"}
    if (type(sample) is not dict or set(sample) != lists | {"configured", "faults"}
            or type(sample["configured"]) is not bool or type(sample["faults"]) is not int or sample["faults"] < 0
            or any(type(sample[k]) is not list for k in lists)
            or any(type(v) is not int for v in sample["failures"])
            or any(type(v) is not list or len(v) != 2 or type(v[0]) is not int or v[0] not in (0, 1)
                   or v[1] is not None and type(v[1]) is not int for v in sample["succeeded"])
            or len(sample["code"]) != len(sample["outcomes"])
            or any(v not in ("server", "suppressed", "other") or
                   (type(c) is not int if v == "server" else c is not None)
                   for v, c in zip(sample["outcomes"], sample["code"]))
            or any(type(e) is not dict or set(e) != {"database", "command"} or type(e["command"]) is not dict
                   or type(e["database"]) is not str for e in sample["events"])):
        raise ValueError("invalid search observation")


def summarize(records, tasks, observed, published):
    result = deadline_samples.compare(records, tasks, observed, published, model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete search helper run")
    return result
