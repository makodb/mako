"""Standalone index build quorum validation and namespace resolution."""
from bson import BSON, Binary, Decimal128, Int64, Regex

from aggregation_replay import capture_commands, capture_wire, compare_pipeline
from replica_commands_cases import STRICT, envelopes, standalone
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame

DB = "commit_quorum"
NAME = "setIndexCommitQuorum"
QUORUM = {"indexNames": ["a"], "commitQuorum": "votingMembers"}
SPEC = {"key": {"a": 1}, "name": "a"}


def operations():
    yield from envelopes([NAME], {NAME: ("c", QUORUM)})
    yield "missing", [{"dropDatabase": 1}], {NAME: "c", **QUORUM}
    for i, target in enumerate([
        "c", "", ".", "..", ".a", "a.b", "a..b", "a.", "x\0y", "x.$y", "$cmd", "system.views",
        "system.profile", "system.buckets.missing", None, True, 1, 0.1, {}, [], Regex("a"),
        Binary(bytes(16), 4), Binary(bytes(16), 3), Binary(b"abc"), "x" * 270,
    ]):
        for j, opts in enumerate([QUORUM, {**QUORUM, "help": True}, {}, {"indexNames": []}]):
            yield f"namespace-{i}-{j}", [], {NAME: target, **opts}
    for i, opts in enumerate([
        {}, {"indexNames": []}, {"commitQuorum": 1}, {"commitQuorum": ""}, {"indexNames": 1},
        {"commitQuorum": False}, {"indexNames": None, "commitQuorum": None}, {"indexNames": [], "extra": 1},
    ]):
        yield f"incomplete-{i}", [], {NAME: "c", **opts}

    yield "empty", [{"create": "c"}], {NAME: "c", **QUORUM}
    yield "built", [{"insert": "c", "documents": [{"_id": 1, "a": 2}]},
                    {"createIndexes": "c", "indexes": [SPEC]}], {NAME: "c", **QUORUM}
    yield "view", [{"create": "v", "viewOn": "c", "pipeline": []}], {NAME: "v", **QUORUM}
    for target in ["c", "v", "missing"]:
        base = {NAME: target, **QUORUM}
        for i, names in enumerate([
            None, False, 0, 1., "a", {}, [], [None], [None, "a"], ["a", None, "b"], [None, 5],
            [1], [{}], [[]], ["a", 1], ["_id_"], ["a"], ["a", "a"], ["unknown"], ["a", "b"],
            [""], ["a\0b"], ["*"],
        ]):
            for j, extra in enumerate([{}, {"help": True}, {"commitQuorum": -1}]):
                yield f"names-{target}-{i}-{j}", [], {**base, "indexNames": names, **extra}
        for i, extra in enumerate([
            {"unknown": 1}, {"collectionUUID": Binary(bytes(16), 4)}, {"force": True},
            {"writeConcern": {"w": 2}}, {"writeConcern": {"w": "majority"}},
            {"readConcern": {"level": "majority"}}, {"readConcern": {"level": "snapshot"}},
            {"maxTimeMS": 10000}, {"comment": {"key": 5}}, {"help": True}, STRICT,
        ]):
            yield f"envelope-{target}-{i}", [], {**base, **extra}

    for i, quorum in enumerate([
        None, True, False, [], {}, {"w": 1}, "", "majority", "votingMembers", "tag", "a\0b",
        0, 1, -1, 50, 51, 100, Int64(1), Int64(2**32 + 1), Int64(-2**32), Int64(2**63 - 1),
        0.9, -0.9, -1.1, 50.99, 51.1, 1e20, float("inf"), float("-inf"), float("nan"),
        *(Decimal128(n) for n in ["-1", "-0.51", "-0.5", "0.5", "1", "50", "50.50", "50.51",
                                  "51", "1E+200", "Infinity", "-Infinity", "NaN"]),
    ]):
        for j, extra in enumerate([{}, {"help": True}, STRICT, {"indexNames": []}]):
            yield f"set-{i}-{j}", [], {NAME: "c", **QUORUM, "commitQuorum": quorum, **extra}
        for j, indexes in enumerate([[SPEC], []]):
            yield f"create-{i}-{j}", [], {"createIndexes": "c", "indexes": indexes, "commitQuorum": quorum}
    yield "drop", [{"drop": "c"}], {NAME: "c", **QUORUM}
    yield "recreate", [{"create": "c"}], {NAME: "c", **QUORUM}


def wire():
    base = [(NAME, "c"), *QUORUM.items()]
    for key in (NAME, *QUORUM):
        for i, duplicate in enumerate([None, 1, False, "other", {}, [], ["a"], [1], "", -1, 51]):
            raw = rawdoc([*base, (key, duplicate), ("$db", DB)]).raw
            yield f"duplicate-{key}-{i}", frame(raw, i % 2)
    for i, fields in enumerate([{}, QUORUM, {"commitQuorum": 1}, {"indexNames": ["a"]},
                                {"help": True, **QUORUM}, {"commitQuorum": -1}, STRICT]):
        for j, key in enumerate(["indexes", "indexNames", "commitQuorum", "extra"]):
            if key not in fields:
                raw = BSON.encode({NAME: "c", **fields, "$db": DB})
                yield f"seq-{i}-{key}", frame(raw, j % 2, sequence=(key, [{"a": 1}]), before=j < 2)


def capture(address, client):
    standalone(address, client)
    try:
        records = capture_commands(address, client, DB, operations())
        return records + capture_wire(address, wire())
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def commit_quorum_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
