"""Initial selection errors versus failed reselection after one retryable command."""

from dataclasses import dataclass

from . import client_batches, monitored_concern
from .client import Call, ClientHistory, event
from .terms import Bind, Contains, Kind, Long, require


SUITE = "retry-selection"
READS = {"find": "find_with_opts", "aggregate": "aggregate"}
WRITES = {"insert": "insert_one", "delete": "delete_one", "update": "update_one"}
METHODS = {**READS, **WRITES}
APIS = tuple("mongoc_collection_" + method for method in METHODS.values())
MESSAGE = "private selection boundary"
ROW = {"_id": 7}
PATCH = {"$set": {"value": 1}}
COLL = "selection_boundary"


@dataclass(frozen=True)
class Case:
    verb: str
    previous: bool
    enabled: bool = True
    release: bool = False

    def __post_init__(self):
        require(self.verb in METHODS and type(self.previous) is bool and type(self.enabled) is bool,
                "registered selection program")
        require(type(self.release) is bool and (not self.release or
                (self.verb in READS and self.previous and self.enabled)), "release prediction for retry reads only")

    @property
    def name(self):
        when = "retry" if self.previous else "initial"
        name = f"peer_selection_{when}_{self.verb}_" + ("on" if self.enabled else "off")
        return name + ("_261" if self.release else "")

    @property
    def rules(self):
        if self.release:
            return ("client.selection_read_261",)
        group = "read" if self.verb in READS else "write"
        condition = ("previous" if self.enabled else "single") if self.previous else "initial"
        return (f"client.selection_{group}_{condition}",)

    def hello(self):
        return monitored_concern.Case().hello() if self.previous else None

    def greeting(self):
        return client_batches.GREETING

    def compile(self):
        reading = self.verb in READS
        req = {"api": "mongoc_collection_" + METHODS[self.verb], "collection": COLL, "selectionCheck": True}
        command = {self.verb: COLL}
        if self.verb == "find":
            req.update(filter=ROW)
            command.update(filter=ROW)
        elif self.verb == "aggregate":
            req.update(pipeline=[{"$match": ROW}], opts={})
            command.update(pipeline=req["pipeline"], cursor={})
        elif self.verb == "insert":
            req.update(document=ROW)
            command.update(documents=[ROW])
        elif self.verb == "update":
            req.update(filter=ROW, update=PATCH)
            command.update(updates=[Contains({"q": ROW, "u": PATCH})])
        else:
            req.update(filter=ROW)
            command.update(deletes=[{"q": ROW, "limit": 1}])

        expected = {"events": [], "success": False}
        if reading:
            expected.update(rows=[])
        replies = ()
        if not self.previous:
            expected["error"] = Contains({"selectionFailure": True, "message": Kind.NONEMPTY})
        else:
            command.update(lsid={"id": Bind("logical", Kind.UUID4)})
            absent = ("autocommit", "startTransaction")
            if not reading and self.enabled:
                command.update(txnNumber=Long(1))
            else:
                absent += ("txnNumber",)
            expected["events"].append(event(command, absent))
            failure = {"ok": 0.0, "code": 91, "codeName": "ShutdownInProgress", "errmsg": MESSAGE}
            if not reading:
                failure["errorLabels"] = ["RetryableWriteError"]
            expected["error"] = Contains({"domain": "server", "code": 91,
                                          "selectionFailure": False, "message": MESSAGE})
            if self.release:
                expected["error"] = Contains({"code": 13053, "selectionFailure": True, "message": Kind.NONEMPTY})
                expected["errorReply"] = {}
            elif reading:
                expected["errorReply"] = Contains(failure)
            replies = (failure,)
        step = Call(self.rules, self.verb if self.previous else None, req, Contains(expected))
        return (ClientHistory(self.name, (step,), profile="replica",
                              retry_reads=reading and self.enabled, retry_writes=not reading and self.enabled),
                replies)


CASES = tuple(Case(verb, previous, enabled)
              for verb in METHODS for previous in (False, True) for enabled in (True, False)) + tuple(
    Case(verb, previous=True, release=True) for verb in READS
)
