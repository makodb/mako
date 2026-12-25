"""Check both GridFS delete sequences before any database can receive them."""

from dataclasses import dataclass, replace

from . import estimated, grid_files, grid_retries
from .client import Call, ClientHistory, event
from .grid_client import Bucket
from .terms import Contains, Long, ObjectId, require


APIS = ("mongoc_client_get_gridfs", "mongoc_gridfs_remove_by_filename", "mongoc_gridfs_destroy")
SELECT = "client.grid_selected_ids"
MULTIPLE = "client.grid_multiple_ids"


def batch(name, rows):
    return {"ok": 1.0, "cursor": {"id": Long(0), "ns": "contract." + name, "firstBatch": rows}}


@dataclass(frozen=True)
class Case:
    count: int

    def __post_init__(self):
        require(type(self.count) is int and self.count in (0, 1, 3), "fixed revision count")

    @property
    def name(self):
        return "peer_grid_remove_" + str(self.count)

    @property
    def rules(self):
        return (MULTIPLE if self.count > 1 else SELECT,)

    def hello(self):
        return estimated.Case(False).hello()

    def compile(self):
        owner = Bucket(self.name)
        _, files, make_files, chunks, make_chunks = owner.setup()
        matches = grid_retries.FILES[:self.count]
        ids = [file.id for file, _ in matches]
        rows = [{"_id": ident} for ident in ids]
        commands = grid_files.by_name(owner, ids)

        def call(api, args, commands):
            events = [event(cmd, ("lsid", "txnNumber")) for cmd in commands]
            expected = Contains({"success": True, "events": events}, ("error",))
            return Call(self.rules, events[0]["name"] if events else None, {"api": api, **args}, expected)

        plan = ClientHistory(self.name, (
            call(APIS[0], {"prefix": self.name}, [chunks, make_chunks, files, make_files]),
            call(APIS[1], {"filename": "abc"}, commands),
            call(APIS[2], {}, [])))
        replies = (batch(owner.chunks, []), {"ok": 1.0}, batch(owner.files, []), {"ok": 1.0},
                   batch(owner.files, rows), {"ok": 1.0, "n": self.count},
                   {"ok": 1.0, "n": sum(len(file.chunks()) for file, _ in matches)})
        return plan, replies


@dataclass(frozen=True)
class RepeatedIndices:
    """An invalid BSON array observed in private output only. No wire encoding."""
    pairs: tuple

    def __post_init__(self):
        require(len(self.pairs) == 3 and all(key == "0" and type(value) is ObjectId
                                            for key, value in self.pairs), "three repeated revision indices")


@dataclass(frozen=True)
class IndexObservation:
    name: str = "peer_grid_remove_3_261"
    rules: tuple = ("client.grid_indices_261",)

    def hello(self):
        return Case(3).hello()

    def compile(self):
        # Reuse every C input and peer reply from the public case.
        # Only the two output predicates and attribution differ.
        original, replies = Case(3).compile()
        steps = [replace(s, rules=self.rules) for s in original.steps]
        remove = steps[1]
        find, *deletes = remove.expect.fields["events"]
        events = [find]
        for entry, name in zip(deletes, ("_id", "files_id"), strict=True):
            command = entry["command"]
            item, = command.fields["deletes"]
            ids = item["q"][name]["$in"]
            indices = RepeatedIndices(tuple(("0", value) for value in ids))
            row = {**item, "q": {name: {"$in": indices}}}
            observed = replace(command, fields={**command.fields, "deletes": [row]})
            events.append({**entry, "command": observed})
        expected = replace(remove.expect, fields={**remove.expect.fields, "events": events})
        steps[1] = replace(remove, expect=expected)
        return replace(original, name=self.name, steps=tuple(steps)), replies


PUBLIC = tuple(Case(n) for n in (0, 1, 3))
DIAGNOSTIC = IndexObservation()
CASES = (*PUBLIC, DIAGNOSTIC)
