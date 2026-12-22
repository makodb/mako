"""Pinned estimated counts, C failure peer and database session projections."""

from dataclasses import dataclass, replace

from . import aggregation, replica, view_cases
from .catalog_client import drop_for_setup
from .client import Call, Client, ClientHistory, event
from .session_client import SessionClient
from .terms import Contains, Kind, Long, require
from .views import Views


API = "mongoc_collection_estimated_document_count"
CLEAN = "client.estimate_cleanup"


def estimate(target, options, count):
    require(set(options) <= {"maxTimeMS", "comment"}, "published estimated count options")
    request = {"api": API, "collection": target, "opts": options}
    cmd = {"count": target, **options}
    absent = tuple(k for k in ("query", "skip", "limit", "maxTimeMS", "comment") if k not in cmd)
    expected = {"events": [event(cmd, absent)], "success": True, "count": Long(count)}
    return Call(("client.monitor", "client.estimate"), "count", request, Contains(expected, ("error",)))


def explicit():
    c = SessionClient("explicit_estimate")
    c.start()
    req = {"api": API, "collection": c.collection, "opts": {}, "useSession": True}
    invalid = Contains({"domain": "command", "invalidArgument": True, "message": Kind.NONEMPTY})
    result = Contains({"events": [], "success": False, "count": Long(-1), "error": invalid})
    c.calls.append(Call(("client.estimate_session",), "count", req, result))
    c.end()
    return c.finish()


def count_case(entry):
    c = Client("estimate_" + entry["suite"] + "_" + str(entry["testIndex"]))
    c.insert(entry["documents"], many=True)
    target, rows = c.collection, c.data
    if entry["source"] == "absent":
        target, rows = c.collection + "_missing", {}
    elif entry["source"] == "view":
        target = c.collection + "_view"
        c.calls.append(drop_for_setup(target, CLEAN))
        v = Views("estimate")
        v.issue(c.collection, {"insert": c.collection, "documents": entry["documents"]})
        c.calls.append(view_cases.client_create(v, target, c.collection, entry["pipeline"]))
        rows = v.model(target).state.data
    else:
        require(entry["source"] == "collection", "unsupported count source")
    c.calls.append(estimate(target, entry["options"], len(rows)))
    return c.finish()


def session_case(entry):
    c = SessionClient("local_source_" + str(entry["testIndex"]))
    c.start()
    c.insert([{"_id": 1}])
    c.end()
    pipeline = entry["pipeline"]
    # In this pipeline no output field depends on which cached record is selected.
    require(len(pipeline) == 4 and pipeline[:2] == [{"$listLocalSessions": {}}, {"$limit": 1}]
            and set(pipeline[2]) == {"$addFields"} and set(pipeline[2]["$addFields"]) == {"dummy"}
            and type(pipeline[2]["$addFields"]["dummy"]) is str
            and not pipeline[2]["$addFields"]["dummy"].startswith("$")
            and pipeline[3] == {"$project": {"_id": 0, "dummy": 1}}, "opaque session projection")
    rows = aggregation.pipeline([{"_id": {}}], pipeline[1:], set(), ordered=True)
    options = entry["options"]
    require(options == {} or options == {"allowDiskUse": True}, "database aggregate options")
    req = {"api": "mongoc_database_aggregate", "collection": "unused", "database": "admin",
           "pipeline": pipeline, "opts": options}
    cmd = {"aggregate": 1, "pipeline": pipeline, "cursor": {}, **options}
    started = {"database": "admin", "name": "aggregate",
               "command": Contains(cmd, () if options else ("allowDiskUse",))}
    expected = Contains({"events": [started], "success": True, "rows": rows}, ("error",))
    c.calls.append(Call(("client.monitor", "client.session_source"), "aggregate", req, expected))
    return replace(c.finish(), profile=replica.STORE)


def histories(vectors):
    yield explicit()
    for item in vectors:
        yield session_case(item) if item["suite"] == "db-aggregate" else count_case(item)


@dataclass(frozen=True)
class Case:
    """The second peer closes the socket after receipt of the single request."""

    close: bool

    @property
    def name(self):
        return "count_socket" if self.close else "count_rejected"

    @property
    def rules(self):
        return ("client.estimate_failure",)

    def hello(self):
        return {"ok": 1.0, "ismaster": True, "helloOk": True, "minWireVersion": 0, "maxWireVersion": 25,
                "maxWriteBatchSize": 100000, "maxBsonObjectSize": 16777216, "maxMessageSizeBytes": 48000000}

    def compile(self):
        target = "estimate_error"
        started = event({"count": target}, ("query", "skip", "limit", "lsid", "txnNumber"))
        request = {"api": API, "collection": target, "opts": {}}
        issue = {"message": Kind.NONEMPTY}
        if not self.close:
            issue.update(domain="server", code=8)
        expected = Contains({"events": [started], "success": False, "error": Contains(issue), "count": Long(-1)})
        call = Call(self.rules, "count", request, expected)
        reply = None if self.close else {"ok": 0, "errmsg": "contract count error", "code": 8}
        return ClientHistory(self.name, (call,)), (reply,)


CASES = (Case(False), Case(True))
