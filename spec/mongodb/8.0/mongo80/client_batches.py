"""Closed libmongoc insert_many experiments with a specification-owned peer."""

from dataclasses import dataclass

from .client import Call, ClientHistory, event
from .terms import Contains, Kind, Number, require
from .writes import write_error


API = "mongoc_collection_insert_many"
COLLECTION = "split"
GREETING = Contains({"name": "isMaster", "opcode": 2004, "namespace": "admin.$cmd",
                     "helloOk": True, "apiVersion": None})


def greeting(case):
    return case.greeting() if hasattr(case, "greeting") else GREETING


@dataclass(frozen=True)
class Case:
    name: str
    count: int
    limit: int
    ordered: bool = True
    conflicts: tuple[int, ...] = ()
    padded: bool = False
    deny_at: int | None = None
    release: bool = False

    def __post_init__(self):
        require(type(self.count) is int and 0 < self.count <= 100_001 and
                type(self.limit) is int and 0 < self.limit <= 100_000 and
                type(self.ordered) is bool and type(self.padded) is bool,
                "bounded split parameters")
        require(type(self.conflicts) is tuple and all(type(i) is int and 0 <= i < self.count
                                                     for i in self.conflicts)
                and tuple(sorted(set(self.conflicts))) == self.conflicts, "unique conflict indices")
        require(not self.padded or self.count <= 10, "bounded padding")
        require(type(self.release) is bool and (not self.release or self.ordered and self.conflicts
                and self.conflicts[0] // self.width < (self.count - 1) // self.width),
                "ordered item failure before the last batch")
        require(self.count <= 10 or self.limit == 100_000,
                "bounded number of batches")
        if self.deny_at is not None:
            require(type(self.deny_at) is int and self.ordered and not self.conflicts
                    and 0 <= self.deny_at < self.count and self.deny_at % self.width == 0,
                    "one denied ordered batch at a batch boundary")

    @property
    def rules(self):
        ids = ["client.split_count", "client.split_events"]
        if self.padded:
            ids.append("client.split_bytes")
        if self.conflicts:
            ids.append("client.split_errors")
            if self.ordered and self.conflicts[0] // self.width < (self.count - 1) // self.width:
                ids.append("client.split_continue_261" if self.release else "client.split_stop")
        if self.deny_at is not None:
            ids.append("client.split_denied")
        return tuple(ids)

    @property
    def width(self):
        # Each padded document uses 1,524 bytes. Two fit even allowing
        # 1 KiB for the envelope. Three alone are over 4 KiB.
        return min(2, self.limit) if self.padded else self.limit

    def hello(self):
        return {"ok": 1.0, "ismaster": True, "helloOk": True, "minWireVersion": 0, "maxWireVersion": 25,
                "maxWriteBatchSize": self.limit, "maxBsonObjectSize": 2048 if self.padded else 16 * 1024 * 1024,
                "maxMessageSizeBytes": 4096 if self.padded else 48_000_000}

    def compile(self):
        """Assume precisely the conflicting identifiers are already present."""
        padding = {"pad": "x" * 1500} if self.padded else {}
        rows = [{"_id": i, **padding} for i in range(self.count)]
        events, replies = [], []
        for start in range(0, self.count, self.width):
            batch = rows[start:start + self.width]
            cmd = {"insert": COLLECTION, "ordered": self.ordered, "documents": batch}
            events.append(event(cmd, ("lsid", "txnNumber")))
            if start == self.deny_at:
                replies.append({"ok": 0.0, "code": 13, "codeName": "Unauthorized", "errmsg": "insert denied"})
                break
            local = [i - start for i in self.conflicts if start <= i < start + len(batch)]
            if self.ordered:
                local = local[:1]
            n = local[0] if self.ordered and local else len(batch) - len(local)
            reply = {"ok": 1.0, "n": n}
            if local:
                reply["writeErrors"] = [{"index": i, "code": 11000, "errmsg": "duplicate key"} for i in local]
            replies.append(reply)
            if self.ordered and local and not self.release:
                break

        # Derive the public result from the input positions independently of
        # the sequence offsets and counts used to construct protocol replies.
        errors = self.conflicts[:1] if self.ordered else self.conflicts
        count = errors[0] if errors and self.ordered else self.count - len(errors)
        if self.release:
            # Each ordered subcommand stops locally. The next begins at
            # the original batch boundary, skipping any unsent suffix.
            first = {}
            for index in self.conflicts:
                first.setdefault(index // self.width, index)
            errors = tuple(first.values())
            count = self.count - sum(min((group + 1) * self.width, self.count) - index
                                     for group, index in first.items())
        fields = {"insertedCount": Number(count, True)}
        result = {"events": events, "success": not errors}
        if errors:
            fields["writeErrors"] = [write_error(i, 11000) for i in errors]
            result["error"] = Contains({"domain": "server", "code": Number(11000, True), "message": Kind.NONEMPTY})
        if self.deny_at is not None:
            fields = {"insertedCount": Number(self.deny_at, True),
                      "errorReplies": [Contains({"ok": Number(0), "code": Number(13, True),
                                                  "errmsg": "insert denied"})]}
            result.update(success=False, error=Contains({"domain": "server", "code": Number(13, True),
                                                        "message": Kind.NONEMPTY}))
        result["reply"] = Contains(fields, ("writeConcernErrors", "insertedId") +
                                   (() if errors else ("writeErrors",)))
        request = {"api": API, "collection": COLLECTION, "documents": rows, "opts": {"ordered": self.ordered}}
        call = Call(self.rules, "insert", request, Contains(result, ("error",) if result["success"] else ()))
        return ClientHistory(self.name, (call,)), tuple(replies)


CASES = (
    Case("count_100001", 100_001, 100_000),
    Case("exact_multiple", 6, 3),
    Case("one_at_a_time", 3, 1, False),
    Case("message_bytes", 5, 100_000, padded=True),
    Case("ordered_first", 8, 3, True, (1, 7)),
    Case("ordered_middle", 8, 3, True, (4, 7)),
    Case("ordered_last", 8, 3, True, (7,)),
    Case("ordered_at_100000", 100_001, 100_000, True, (1,)),
    Case("ordered_first_261", 8, 3, True, (1, 7), release=True),
    Case("ordered_middle_261", 8, 3, True, (4, 7), release=True),
    Case("ordered_at_100000_261", 100_001, 100_000, True, (1,), release=True),
    Case("denied_first", 8, 3, deny_at=0),
    Case("denied_middle", 8, 3, deny_at=3),
    Case("unordered_offsets", 8, 3, False, (1, 3, 5, 7)),
    Case("unordered_bytes", 5, 100_000, False, (1, 3, 4), True),
)
