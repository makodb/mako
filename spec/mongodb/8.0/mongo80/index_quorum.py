"""Commit quorum on one build, in a replica of data-bearing voters."""

from dataclasses import dataclass, replace

from .catalog_client import CatalogClient
from .catalog_options import base, definition, enumerate_indexes
from .histories import read_all
from .terms import Contains, Kind, Step, fail, require

COMMAND = "setIndexCommitQuorum"
DEFAULT = "votingMembers"
MAJORITY = "majority"
NAMES = ("by_x", "by_y")


def votes(value, members):
    require(type(members) is int and members > 0, "positive number of voting data nodes")
    if value == DEFAULT:
        return members
    if value == MAJORITY:
        return members // 2 + 1
    require(type(value) is int and 0 <= value <= members, "untagged, achievable quorum")
    return value


@dataclass(frozen=True)
class Build:
    names: tuple[str, ...]
    voters: int
    quorum: str | int = DEFAULT
    active: bool = True

    def __post_init__(self):
        require(type(self.names) is tuple and self.names and type(self.active) is bool
                and all(type(n) is str and n for n in self.names)
                and len(set(self.names)) == len(self.names), "distinct names for one build")
        votes(self.quorum, self.voters)

    def change(self, names, requested):
        """Return the successor and whether a change can apply within this profile."""
        threshold = votes(requested, self.voters)
        if (type(names) not in (list, tuple) or any(type(n) is not str for n in names)
                or not self.active or not votes(self.quorum, self.voters) or not threshold
                or len(names) != len(self.names) or set(names) != set(self.names)):
            return self, False
        return replace(self, quorum=requested), True

    def ready(self, prepared):
        require(type(prepared) is int and 1 <= prepared <= self.voters, "primary included in prepared nodes")
        return prepared >= votes(self.quorum, self.voters)


def command(collection, names, requested, label):
    return {COMMAND: collection, "indexNames": list(names), "commitQuorum": requested, "comment": label}


def finished(name, initial):
    m = base("quorum_" + name, "replica")
    m.issue({"createIndexes": m.collection, "indexes": [definition("x", unique=True), definition("y")],
             "commitQuorum": initial})
    build = Build(NAMES, 1, initial, active=False)
    enumerate_indexes(m, 10)
    for keys, value in ((NAMES, MAJORITY), (NAMES[:1], 1), (("unknown",), DEFAULT)):
        successor, changes = build.change(keys, value)
        require(not changes and successor == build, "no active builder")
        cmd = command(m.collection, keys, value, {"phase": "finished"})
        m.steps.append(Step(("wire.frame", "wire.body", "quorum.finished"), {**cmd, "$db": m.database}, fail()))
    enumerate_indexes(m, 10)
    m.issue({"insert": m.collection, "documents": [{"_id": 7, "x": 1}]})
    read_all(m)
    return m.finish()


def histories():
    yield finished("default", DEFAULT)
    yield finished("disabled", 0)
    m = base("quorum_missing", "replica")
    req = command(m.collection, NAMES, 1, ["before", "creation"])
    m.steps.append(Step(("wire.frame", "wire.body", "quorum.absent"), {**req, "$db": m.database}, fail()))
    enumerate_indexes(m, 10)
    read_all(m)
    yield m.finish()


def client():
    c = CatalogClient("quorum_finished")
    c.insert([{"_id": 1, "x": 10, "y": -1}])
    c.catalog.exists = True
    c.create([{"keys": {"x": 1}, "options": {"name": "by_x", "unique": True}},
              {"keys": {"y": 1}, "options": {"name": "by_y"}}])
    c.indexes()
    req = command(c.collection, NAMES, MAJORITY, "finished")
    c.call("command_simple", {"command": req}, ("client.quorum_finished",), [req],
           success=False, reply=fail(), absent=("writeConcern", "readConcern"),
           error=Contains({"domain": "server", "code": Kind.INTEGER, "message": Kind.NONEMPTY}))
    c.indexes()
    c.find({}, sort={"_id": 1})
    return replace(c.finish(), profile="replica")
