"""Standalone parameter validation, BSON normalization and durable config records."""
from bson import BSON, Decimal128, Int64, Timestamp
from aggregation_replay import capture_commands, capture_wire, compare_pipeline
from replica_commands_cases import envelopes, standalone, STRICT
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame

GET, SET = "getClusterParameter", "setClusterParameter"
READ = "defaultMaxTimeMS"
IMAGE = "changeStreamOptions"
FLE = "fleCompactionOptions"
FIELDS = {
    "addOrRemoveShardInProgress": {"inProgress": True},
    IMAGE: {"preAndPostImages": {"expireAfterSeconds": 80}},
    "changeStreams": {"expireAfterSeconds": Int64(700)},
    "configServerReadPreferenceForCatalogQueries": {"mustAlwaysUseNearest": True},
    "ddlLockOptimisticRecoveryWaitTimeout": {"timeInMs": 42},
    READ: {"readOperations": Int64(240)},
    FLE: {"maxCompactionSize": 2048, "maxAnchorCompactionSize": 4096, "maxESCEntriesPerCompactionDelete": 900},
    "internalQueryCutoffForSampleFromRandomCursor": {"sampleCutoff": 0.3},
    "pauseMigrationsDuringMultiUpdates": {"enabled": True},
    "shardedClusterCardinalityForDirectConns": {"hasTwoOrMoreShards": True},
}
BASE = {GET: (READ, {}), SET: ({READ: {"readOperations": 800}}, {})}


def operations():
    yield "defaults", [], {GET: "*"}
    yield from envelopes([GET, SET], BASE)
    for i, value in enumerate([
        "*", ["*"], [READ], [READ, READ], [READ, IMAGE, READ], [None], [1], [READ, 0],
        [READ, None], [READ, {"readOperations": 1}], ["doesNotExist", 2], [READ, "bad"],
        [None, READ], "unknown", "a\0b", ".bad", ["", ""], [],
    ]):
        for j, opts in enumerate([{}, {"help": True}, STRICT, {"maxTimeMS": -1}]):
            yield f"get-{i}-{j}", [], {GET: value, **opts}
    for key in ["omitInFTDC", "showDetails", "unknown"]:
        for i, value in enumerate([None, 1, True, False, "x", {}]):
            for name, (first, _) in BASE.items():
                yield f"opts-{key}-{i}-{name}", [], {name: "*" if name == GET else first, key: value}
    for i, value in enumerate([{}, {"": {}}, {"unknown": {}}, {"unknown": 1, READ: {}},
                                {READ: {"readOperations": 91}, "unknown": 1},
                                {READ: None}, {READ: []}, {READ: "bad"}, {READ: True}]):
        for j, extra in enumerate([{}, {"help": True}, {"writeConcern": {}}, {"maxTimeMS": -1}]):
            yield f"set-{i}-{j}", [], {SET: value, **extra}
    values = [None, True, False, "x", {}, [], -1, 0, 1, 250, 0.0, -0.5, 0.8, 1.0, 2.5,
              Int64(0), Int64(2**45), Decimal128("12.5"), Decimal128("2.9"), Decimal128("1E3")]
    for name, opts in FIELDS.items():
        yield f"before-{name}", [], {GET: name}
        for i, option in enumerate([{}, {"wat": 2}, {"_id": name}, {"clusterParameterTime": Timestamp(1, 1)},
                                    {**opts, "wat": 1}, {**opts, "clusterParameterTime": None}, opts]):
            yield f"format-{name}-{i}", [], {SET: {name: option}}
            yield f"read-{name}-{i}", [], {GET: name}
        for key in opts:
            for i, value in enumerate(values):
                yield f"field-{name}-{key}-{i}", [], {SET: {name: {key: value}}}
                yield f"result-{name}-{key}-{i}", [], {GET: name}
        yield f"set-valid-{name}", [], {SET: {name: opts}}
    yield "updated", [], {GET: "*"}
    for i, option in enumerate([{}, {"wat": 1}, {"expireAfterSeconds": "off", "wat": 1},
                                *[{"expireAfterSeconds": v} for v in [*values, "off", "OFF"]]]):
        yield f"image-{i}", [], {SET: {IMAGE: {"preAndPostImages": option}}}
        yield f"image-result-{i}", [], {GET: IMAGE}
    # Read the stored BSON independently, including its original numeric width.
    for i, (name, options) in enumerate(FIELDS.items()):
        yield f"physical-{i}", [{SET: {name: options}}], {
            "count": "clusterParameters", "$db": "config",
            "query": {"_id": name, **options, "clusterParameterTime": {"$type": "timestamp"}}}
    yield "direct-update", [{"update": "clusterParameters", "$db": "config",
                              "updates": [{"q": {"_id": READ}, "u": {"$set": {"readOperations": 330}}}]}], {GET: READ}
    yield "direct-delete", [{"delete": "clusterParameters", "$db": "config",
                              "deletes": [{"q": {"_id": READ}, "limit": 1}]}], {GET: READ}
    for i, record in enumerate([
        {"_id": "missing", "x": 1}, {"_id": 1}, {"_id": READ, "readOperations": -9},
        {"_id": READ, "unknown": True}, {"_id": READ, "readOperations": "s"},
        {"_id": IMAGE, "preAndPostImages": {"expireAfterSeconds": -1}},
        {"_id": "changeStreams", "expireAfterSeconds": 0},
    ]):
        for bypass in [False, True]:
            yield f"direct-bad-{i}-{bypass}", [], {
                "insert": "clusterParameters", "documents": [record], "$db": "config",
                "bypassDocumentValidation": bypass}
    delete = {"delete": "clusterParameters", "$db": "config", "deletes": [{"q": {"_id": READ}, "limit": 1}]}
    for i, attr in enumerate([{}, {"clusterParameterTime": 3}, {"clusterParameterTime": Timestamp(101, 2)}]):
        record = {"_id": READ, "readOperations": 7070, **attr}
        yield f"direct-time-{i}", [delete, {"insert": "clusterParameters", "$db": "config",
                                            "documents": [record]}], {GET: READ}
    for i, value in enumerate([-1, "s", 120, 0, None, Decimal128("1.8")]):
        for modify in [False, True]:
            change = {"$set": {"readOperations": value}}
            command = ({"findAndModify": "clusterParameters", "query": {"_id": READ}, "update": change,
                        "new": True} if modify else {"update": "clusterParameters", "updates": [
                            {"q": {"_id": READ}, "u": change}]})
            yield f"direct-change-{i}-{modify}", [], {**command, "$db": "config"}
            yield f"direct-verify-{i}-{modify}", [], {GET: READ}


def wire():
    for name, (first, _) in BASE.items():
        for i, extra in enumerate([
            [(name, first)], [(name, False)], [("help", True), ("help", False)],
            [("comment", 1), ("comment", 2)], [("unknown", 1), ("unknown", 1)],
            [("omitInFTDC", True), ("omitInFTDC", False)],
            [("readConcern", rawdoc([("level", "local"), ("level", "bad")]))],
            [("writeConcern", {}), ("writeConcern", {"w": 1})],
        ]):
            command = rawdoc([(name, first), *extra, ("$db", "admin")]).raw
            for flags in [0, 1]:
                yield f"raw-{name}-{i}-{flags}", frame(command, flags)
        for i, extra in enumerate([{}, {"help": True}, {"maxTimeMS": -1}, STRICT]):
            command = BSON.encode({name: first, **extra, "$db": "admin"})
            yield f"sequence-{name}-{i}", frame(command, i % 2, sequence=("extra", [{}]))
    for i, (name, options) in enumerate(FIELDS.items()):
        key, value = next(iter(options.items()))
        duplicate = rawdoc([(key, value), (key, value)])
        command = rawdoc([(SET, rawdoc([(name, duplicate)])), ("$db", "admin")]).raw
        yield f"duplicate-{name}", frame(command, i % 2)


def capture(address, client):
    standalone(address, client)
    with client(address) as conn:
        records = conn.config.clusterParameters
        query = {"_id": {"$in": list(FIELDS)}}
        saved = list(records.find(query))
        exists = "clusterParameters" in conn.config.list_collection_names()
        try:
            records.delete_many(query)
            rows = capture_commands(address, client, "admin", operations())
            return rows + capture_wire(address, wire())
        finally:
            if exists:
                records.delete_many(query)
                if saved:
                    records.insert_many(saved)
            else:
                records.drop()


def cluster_parameters_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
