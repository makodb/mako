"""Read and update supported server parameters, including mixed update ordering."""
from bson import BSON, Decimal128, Int64
from pymongo.errors import OperationFailure

from connection_diagnostic_cases import SID, VALUES
from transaction_command_raw_cases import wire_command
from transaction_generic_cases import rawdoc

DISK = "allowDiskUseByDefault"
HISTORY = "minSnapshotHistoryWindowInSeconds"
LIFETIME = "transactionLifetimeLimitSeconds"
DRIFT = "maxAcceptableLogicalClockDriftSecs"
INTERVAL = "periodicNoopIntervalSecs"
NOOPS = "writePeriodicNoops"
CHECKS = {"dbCheckHealthLogEveryNBatches": 25, "dbCheckMaxRunsOnQueue": 5, "maxDbCheckMBperSec": 1}
RESHARD = {"reshardingDelayBeforeRemainingOperationTimeQueryMillis": 30_000,
           "reshardingMinimumOperationDurationMillis": 300_000}
TTL_COUNTS = {"ttlIndexDeleteTargetDocs": 50_000, "ttlIndexDeleteTargetTimeMS": 1000,
              "ttlMonitorSleepSecs": 60, "ttlMonitorSubPassTargetSecs": 60}
TTL_FLAGS = ["ttlMonitorBatchDeletes", "ttlMonitorEnabled"]
TTL_NAMES = sorted([*TTL_COUNTS, *TTL_FLAGS])
NAMES = [DISK, "authenticationMechanisms", "dbCheckHealthLogEveryNBatches", "dbCheckMaxRunsOnQueue",
         "disableLogicalSessionCacheRefresh",
         "enableLocalhostAuthBypass", "enableTestCommands",
         "featureCompatibilityVersion",
         "localLogicalSessionTimeoutMinutes", "logicalSessionRefreshMillis", DRIFT, "maxDbCheckMBperSec", "maxSessions",
         HISTORY, INTERVAL, *RESHARD, "scramIterationCount", "scramSHA256IterationCount", "sslMode", "tlsMode", LIFETIME,
         *TTL_NAMES, NOOPS]
COMMANDS = ("getParameter", "setParameter")
RUNTIME = [DISK, *CHECKS, HISTORY, *RESHARD, "scramIterationCount", "scramSHA256IterationCount", "sslMode", "tlsMode", LIFETIME,
           *TTL_NAMES, NOOPS]


def cases():
    all_names = dict.fromkeys(reversed(NAMES), 1)
    for name in COMMANDS:
        opts = {"maxSessions": 1} if name == "getParameter" else {DISK: True}
        for db in ("admin", "test"):
            for v in VALUES:
                yield BSON.encode({name: v, **opts, "$db": db})
            for fields in [{"unknown": 1}, {"apiVersion": "1"}, {"apiVersion": "1", "apiStrict": True},
                           {"apiVersion": "2"}, {"lsid": SID}, {"lsid": SID, "txnNumber": Int64(1)},
                           {"autocommit": False}, {"maxTimeMS": -1}, {"lsid": {}},
                           {"readConcern": {"level": "majority"}}, {"readConcern": {"level": "local"}},
                           {"writeConcern": {"w": 1}}]:
                yield BSON.encode({name: 1, **opts, **fields, "$db": db})
        yield BSON.encode({name: 1, "$db": "admin"})
        yield BSON.encode({name: 1, "unknown": True, "$db": "admin"})
        yield rawdoc([(name, 1), (DISK, 0), (DISK, 1), ("$db", "admin")]).raw
    for option in ("showDetails", "setAt", "allParameters"):
        for value in [*VALUES, "startup", "runtime", "both", "any"]:
            if option == "allParameters" and value:
                continue
            yield BSON.encode({"getParameter": {option: value}, **all_names, "$db": "admin"})
    for selector in [1, {}, {"showDetails": True}, {"setAt": "runtime"}, {"setAt": "startup"},
                     {"showDetails": True, "setAt": "runtime"}, {"bad": True}]:
        for names in [all_names, {DISK: 0}, {"maxSessions": False}, {"unknown": 1}]:
            yield BSON.encode({"getParameter": selector, **names, "$db": "admin"})
    for field in [*NAMES[1:], "unknown"]:
        yield BSON.encode({"setParameter": 1, DISK: False, field: 1, "$db": "admin"})
        yield BSON.encode({"getParameter": 1, DISK: 1, "$db": "admin"})
    for field in ["sslMode", "tlsMode"]:
        for value in ["allowTLS", "preferTLS", "requireTLS", "preferSSL", "disabled", False, None, {}]:
            yield BSON.encode({"setParameter": 1, field: value, "$db": "admin"})
        yield rawdoc([("setParameter", 1), (field, "disabled"), (field, "preferTLS"), ("$db", "admin")]).raw
    for field, default in [("scramIterationCount", 10000), ("scramSHA256IterationCount", 15000)]:
        for value in [*VALUES, 4999, 5000, 5201.4, "5400", -1, Int64(2**31), float("inf"), float("nan"),
                      Decimal128("5043.9"), Decimal128("4999.999999999999999999"), Decimal128("Infinity"),
                      Decimal128("1E100"), Decimal128("NaN"), default]:
            yield BSON.encode({"setParameter": 1, field: value, "$db": "admin"})
            yield BSON.encode({"getParameter": 1, field: 1, "$db": "admin"})
    for field, default in [(HISTORY, 300), (LIFETIME, 60), *RESHARD.items(), *TTL_COUNTS.items(), *CHECKS.items()]:
        limits = [100, 101, 10_000, 10_001] if field in CHECKS else []
        for value in [*VALUES, 0, 1, 2, -1, 4.5, True, False, "3", Int64(4), Int64(2**33), *limits,
                      float("inf"), float("nan"), Decimal128("3.8"), Decimal128("NaN"), default]:
            yield BSON.encode({"setParameter": 1, field: value, "$db": "admin"})
            yield BSON.encode({"getParameter": 1, field: 1, "$db": "admin"})
    for key in (DISK, NOOPS, *TTL_FLAGS):
        for value in [*VALUES, "false", False, True]:
            yield BSON.encode({"setParameter": 1, key: value, "$db": "admin"})
            yield BSON.encode({"getParameter": 1, key: 1, "$db": "admin"})


def capture(address):
    return [(command, wire_command(address, command)) for command in cases()]


def spill_policy(address, client):
    with client(address) as connection, client(address) as observer:
        db = connection.parameter_probe
        connection.drop_database(db.name)
        db.rows.insert_many([{"_id": i, "n": 119-i} for i in range(120)])
        # A large computed payload avoids transferring the entire sort input
        # over the driver socket. Request only the first sorted document.
        stages = [{"$set": {"payload": {"$literal": "x" * (1024 * 1024)}}}, {"$sort": {"n": 1}}]

        def sort(should_succeed, **options):
            try:
                with db.rows.aggregate(stages, batchSize=1, **options) as cursor:
                    assert should_succeed and next(cursor)["n"] == 0
            except OperationFailure as error:
                assert not should_succeed and error.code == 292, error.details

        admin = connection.admin
        try:
            assert admin.command({"setParameter": 1, DISK: False})["was"] is True
            assert observer.admin.command({"getParameter": 1, DISK: 1})[DISK] is False
            sort(False)
            sort(True, allowDiskUse=True)
            assert admin.command({"setParameter": 1, DISK: True})["was"] is False
            sort(True)
            sort(False, allowDiskUse=False)
        finally:
            admin.command({"setParameter": 1, DISK: True})
            connection.drop_database(db.name)


def server_parameters(addresses, client):
    actual, expected = [capture(address) for address in addresses]
    differences = [(i, BSON(command).decode(), BSON(left).decode(), BSON(right).decode())
                   for i, ((command, left), (_, right)) in enumerate(zip(actual, expected, strict=True)) if left != right]
    assert not differences, (len(differences), differences[:3])
    count = len(expected)
    for selector in ["*", {"allParameters": True}, {"allParameters": True, "showDetails": True},
                     {"allParameters": True, "setAt": "startup"}, {"allParameters": True, "setAt": "runtime"}]:
        replies = []
        for address in addresses:
            with client(address) as connection:
                replies.append(connection.admin.command({"getParameter": selector}))
        subset = {key: value for key, value in replies[1].items() if key in NAMES or key == "ok"}
        assert BSON.encode(replies[0]) == BSON.encode(subset), (replies[0], subset)
        count += 1
    for address in addresses:
        spill_policy(address, client)
    return count + 7
