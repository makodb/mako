"""Partial bulk results when getMore and the following cleanup both fail."""

from dataclasses import dataclass

from . import bulk, estimated
from .client import Call, ClientHistory
from .terms import Bind, Contains, Kind, Long, Ref, require


SUITE = "bulk-cleanup"
API = "mongoc_bulkwrite_execute"
CURSOR = Long(2**33 + 701)
PAGE_ERROR = {"ok": 0.0, "code": 8, "errmsg": "cannot retrieve next result"}
CLOSE_ERROR = {"ok": 0.0, "code": 43, "errmsg": "cursor no longer available"}
CLOSED = {"ok": 1.0, "cursorsKilled": [CURSOR], "cursorsNotFound": [], "cursorsAlive": [], "cursorsUnknown": []}


def attempts(events, replies):
    records = []
    for index, (event, reply) in enumerate(zip(events, replies, strict=True)):
        key = f"bulkRequest{index}"
        name = event["name"]
        records.append({"phase": "started", "commandName": name, "requestId": Bind(key, Kind.INT64)})
        end = {"phase": "succeeded", "commandName": name, "requestId": Ref(key)}
        if not reply["ok"]:
            end.update(phase="failed", failure=Contains(dict(reply)))
        records.append(end)
    return records


@dataclass(frozen=True)
class Case:
    ordered: bool
    close_error: bool

    def __post_init__(self):
        require(type(self.ordered) is bool and type(self.close_error) is bool, "bulk cleanup switches")

    @property
    def name(self):
        return f"bulk_cleanup_{int(self.ordered)}_{int(self.close_error)}"

    @property
    def rules(self):
        return ("client.bulk_cleanup_failed" if self.close_error else "client.bulk_cleanup_control",)

    def hello(self):
        return estimated.Case(False).hello()

    def compile(self):
        ns = "contract." + self.name
        docs = [{"_id": 15}, {"_id": 25}]
        args = {"api": API, "ordered": self.ordered, "verboseResults": True, "observeAttempts": True,
                "models": [{"insertOne": {"namespace": ns, "document": d}} for d in docs]}
        body = {"bulkWrite": 1, "ordered": self.ordered, "errorsOnly": False, "nsInfo": [{"ns": ns}],
                "ops": [{"insert": 0, "document": d} for d in docs]}
        more = {"getMore": CURSOR, "collection": "$cmd.bulkWrite"}
        close = {"killCursors": "$cmd.bulkWrite", "cursors": [CURSOR]}
        events = [{"name": next(iter(cmd)), "database": "admin", "command": Contains(cmd, ("lsid", "txnNumber"))}
                  for cmd in (body, more, close)]
        counts = {**dict.fromkeys(bulk.COUNTS, 0), "nInserted": 2}
        # The server reports two inserts. Just one individual confirmation
        # reached the client. An unordered first page need not start at zero.
        i = 0 if self.ordered else 1
        page = {"id": CURSOR, "ns": "admin.$cmd.bulkWrite", "firstBatch": [{"ok": 1.0, "idx": i, "n": 1}]}
        replies = ({"ok": 1.0, **counts, "cursor": page}, dict(PAGE_ERROR),
                   dict(CLOSE_ERROR if self.close_error else CLOSED))
        result = {key + "Count": Long(counts["n" + key.title()])
                  for key in ("inserted", "upserted", "matched", "modified", "deleted")}
        result.update(insertResults={str(i): {"insertedId": docs[i]["_id"]}}, updateResults={}, deleteResults={})
        exception = Contains({"writeErrors": {}, "writeConcernErrors": {}, "topLevelError": True,
                              "code": PAGE_ERROR["code"], "domain": "server", "message": Kind.NONEMPTY,
                              "invalidArgument": False, "errorReply": dict(PAGE_ERROR)})
        outcome = Contains({"success": False, "result": result, "exception": exception, "events": events,
                            "attemptEvents": attempts(events, replies)}, ("error",))
        call = Call(self.rules, "bulkWrite", args, outcome)
        return ClientHistory(self.name, (call,)), replies


CASES = tuple(Case(order, failed) for order in (True, False) for failed in (False, True))
