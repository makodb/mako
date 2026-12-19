"""Feature version admission and compaction requests against ordinary collections."""
from bson import BSON, Binary, Decimal128, Int64, Timestamp
from aggregation_replay import capture_commands, capture_wire, compare_pipeline
from replica_commands_cases import envelopes, standalone, STRICT
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame

FCV = "setFeatureCompatibilityVersion"
FEATURE = "featureCompatibilityVersion"
COMPACT = "compactStructuredEncryptionData"
DB = "feature_commands_tests"
TOKENS = {"compactionTokens": {}}
BASE = {FCV: ("8.0", {"confirm": True}), COMPACT: ("c", TOKENS)}
VALUES = [None, False, True, -1, 0, 1, .5, 1.0, Int64(21), Decimal128("0.5"),
          "x", "start", "prepare", "complete", "abort", {}, [], Timestamp(1, 1)]


def commands():
    yield from envelopes([FCV, COMPACT], BASE)
    for i, value in enumerate(["", "latest", "7.0", "7.3", "8", "8.0", "8.0.0", "8.1", "6.0",
                               "7.0\0x", None, 7.3, True, {}, []]):
        # Never send a confirmed downgrade to an earlier supported version.
        options = [{}, {"confirm": False}, {"help": True}, {"maxTimeMS": -1},
                   {"confirm": "bad"}, STRICT, {"unknown": 1}, {"writeConcern": {"w": 2}}]
        if value != "7.0":
            options += [{"confirm": True}, {"confirm": 1, "writeConcern": {"w": "majority"}}]
        for j, fields in enumerate(options):
            yield f"version-{i}-{j}", [], {FCV: value, **fields}
    for key in ["confirm", "phase", "fromConfigServer", "changeTimestamp", "downgradeOnDiskChanges"]:
        for i, value in enumerate(VALUES):
            for j, opts in enumerate([{}, {"confirm": True}, {"help": True}, {"maxTimeMS": -1}]):
                yield f"field-{key}-{i}-{j}", [], {FCV: "8.0", **opts, key: value}
    for i, selector in enumerate([1, {}, {"showDetails": True}, {"setAt": "runtime"},
                                  {"setAt": "startup"}, {"showDetails": True, "setAt": "startup"}]):
        yield f"read-{i}", [], {"getParameter": selector, FEATURE: 1}
    for i, value in enumerate(["8.0", {"version": "8.0"}, False, True, None]):
        yield f"set-{i}", [], {"setParameter": 1, FEATURE: value}

    names = ["absent", ".bad", "x\0y", "", "$bad", "system.views", "v", "c", "system.buckets.c",
             "a.b", 1, None, 0, False, {}, [], Binary(b"1"*16, 4)]
    for state, setup in [
        ("fresh", []),
        ("created", [{"create": "c", "$db": DB}]),
        ("view", [{"create": "v", "viewOn": "c", "pipeline": [], "$db": DB}]),
        ("dropped", [{"dropDatabase": 1, "$db": DB}]),
    ]:
        yield f"setup-{state}", setup, {COMPACT: "absent", **TOKENS, "$db": DB}
        for i, name in enumerate(names):
            for j, opts in enumerate([{}, TOKENS, {**TOKENS, "help": True}, {**TOKENS, "maxTimeMS": -1},
                                      {**TOKENS, "unknown": 1}, {**TOKENS, "writeConcern": {}}]):
                yield f"target-{state}-{i}-{j}", [], {COMPACT: name, **opts, "$db": DB}
    for key in ["compactionTokens", "encryptionInformation", "dryRun", "collectionUUID", "cleanupTokens"]:
        for i, value in enumerate([*VALUES, {"a": 1}, {"schema": {}}, {"a": Binary(b"t" * 32)}]):
            yield f"option-{key}-{i}", [], {COMPACT: "c", **TOKENS, key: value, "$db": DB}
    for key in ["schema", "type", "crudProcessed", "deleteTokens", "unknown"]:
        for i, value in enumerate([*VALUES, {"x": 1}]):
            for j, opts in enumerate([{}, {"schema": {}}]):
                yield f"info-{key}-{i}-{j}", [], {
                    COMPACT: "c", **TOKENS, "encryptionInformation": {**opts, key: value}, "$db": DB}


def wire():
    for name, (target, options) in BASE.items():
        key, value = next(iter(options.items()))
        for i, fields in enumerate([
            [(name, target)], [(name, False)], [(key, value)], [(key, False)],
            [("help", True), ("help", False)], [("unknown", 1), ("unknown", 1)],
            [("phase", "start"), ("phase", "prepare")], [("comment", 1), ("comment", 2)],
            [("readConcern", rawdoc([("level", "local"), ("level", "bad")]))],
            [("writeConcern", {}), ("writeConcern", {"w": 1})],
            [("encryptionInformation", rawdoc([("schema", {}), ("schema", {})]))],
        ]):
            command = rawdoc([(name, target), *options.items(), *fields, ("$db", "admin")]).raw
            for flags in [0, 1]:
                yield f"raw-{name}-{i}-{flags}", frame(command, flags)
        for i, extra in enumerate([{}, {"help": True}, {"maxTimeMS": -1}, STRICT]):
            command = BSON.encode({name: target, **options, **extra, "$db": "admin"})
            yield f"sequence-{name}-{i}", frame(command, i % 2, sequence=("extra", [{}]))


def capture(address, client):
    standalone(address, client)
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, "admin", commands()) + capture_wire(address, wire())
        finally:
            conn.drop_database(DB)


def feature_commands_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
