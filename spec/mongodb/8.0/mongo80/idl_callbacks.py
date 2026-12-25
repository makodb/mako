"""Value checks supported by published examples for named IDL callbacks.

A check covers a particular input condition. It does not assert that
the command succeeds or that a server accepts every other spelling.
Unmodeled forms yield None and retain their separate audit count.
"""

from dataclasses import dataclass
from typing import Callable

from . import bson_types, terms as t


@dataclass(frozen=True)
class Constraint:
    check: Callable[[object, dict, str], bool | None]
    condition: str
    evidence: tuple[str, ...]


def collection_name(value, scope, field):
    if type(value) is t.CollectionOf:
        # resolve() extracts the nonempty suffix only after checking
        # the bound namespace in the originating database.
        namespace = scope.get(value.namespace.name)
        if type(namespace) is t.NamespaceIn and namespace.database == value.database:
            return True
    if type(value) is str:
        if not value or "\x00" in value:
            return False
        if value in ("$cmd.listCollections", "$cmd.bulkWrite"):
            return True
        if (value.isascii() and (value[0].isalpha() or value[0] == "_")
                and all(ch.isalnum() or ch in "_-" for ch in value)):
            return True
    return None


def view_source(value, scope, field):
    if type(value) is str:
        return bool(value)
    return None


def series_field(value, scope, field):
    if type(value) is str:
        if "." in value or field == "metaField" and value == "_id":
            return False
        if value.isascii() and value.isidentifier():
            return True
    return None


def engine_defaults(value, scope, field):
    if type(value) is dict and set(value) == {"wiredTiger"}:
        return type(value["wiredTiger"]) is dict
    return None


def bson_name(value, scope, field):
    if type(value) is str:
        return value in bson_types.CODES.values()
    return None


def shard_id(value, scope, field):
    if type(value) is str:
        if not value:
            return False
        if value.isascii() and value.isidentifier():
            return True
    return None


def key_pattern(value, scope, field):
    if type(value) is not dict:
        return None
    if not value:
        return False
    hashed = 0
    for name, direction in value.items():
        for i, part in enumerate(name.split(".")):
            if not part or part.startswith("$") and (not i or part not in ("$id", "$ref", "$db")):
                return False
            if not part.isascii() or "\x00" in part:
                return None
        if type(direction) in (int, t.Long, float):
            if direction != 1:
                return False
        elif type(direction) is str and direction == "hashed":
            hashed += 1
        elif type(direction) in (str, dict):
            return False
        else:
            return None
    return True if hashed <= 1 else None


SHARD = "ShardId::validate"
KEY = "validateShardKeyPattern"
def parent_selector(value, scope, field):
    # The outer check covers membership. The declared fields themselves
    # check UUID subtypes and owner values. Keep these verdicts distinct.
    if type(value) is dict:
        return set(value) == {"id", "uid"}
    return None


def staleness(value, scope, field):
    if type(value) in (float, t.Decimal128):
        from .numeric_order import key
        ordered, exact = key(value)
        # safeInt64 admits all numeric BSON types. Restrict this callback
        # witness to integral seconds in the same range as the integer cases.
        if not ordered or not -(2**31) <= exact < 2**31 or exact != int(exact):
            return None
        value = int(exact)
    if type(value) in (int, t.Long):
        if value == 0 or 90 <= value <= 2**31 - 1:
            return True
        if value < 90 or value == 2**63 - 1:
            return False
    return None


PARENT = "kill_sessions::validateLsid"
STALENESS = "validateMaxStalenessSecondsExternal"
BSON_NAME = "isValidBSONTypeName"
VIEW_ON = "create_command_validation::validateViewOnNotEmpty"
TIME_META = "validateTimeAndMetaField"
STORAGE = "collection_options_validation::validateStorageEngineOptions"
GET_MORE = "query_request_helper::validateGetMoreCollectionName"
CALLBACKS = {
    PARENT: Constraint(parent_selector, "Full parent pattern with id and uid and no internal fields", (
        "release/src/mongo/db/session/kill_sessions.idl#L94-L105",
        "release/src/mongo/db/session/logical_session_id.idl#L70-L88",
        "release/jstests/sharding/internal_txns/kill_sessions.js#L87-L104",
        "manual/reference/command/killAllSessionsByPattern.txt#L53-L76",
    )),
    STALENESS: Constraint(staleness, "Integral wire seconds, zero or at least 90 in the signed int32 interval", (
        "release/src/mongo/client/read_preference.idl#L80-L85",
        "release/src/mongo/db/basic_types.idl#L71-L79",
        "release/src/mongo/client/read_preference_test.cpp#L80-L88",
        "release/src/mongo/client/read_preference_test.cpp#L251-L277",
        "drivers/server-selection/server-selection.md#L297-L299",
    )),
    SHARD: Constraint(shard_id, "Nonempty shard identifier, independent of membership", (
        "release/src/mongo/db/shard_id_test.cpp#L45-L59",
        "release/src/mongo/s/request_types/move_primary.idl#L43-L47",
        "release/src/mongo/s/request_types/move_range_request.idl#L64-L68",
        "release/src/mongo/s/request_types/remove_shard.idl#L43-L49",
        "release/src/mongo/s/request_types/merge_chunk_request.idl#L104-L117",
        "manual/reference/command/movePrimary.txt#L18-L35",
        "manual/reference/command/moveRange.txt#L76-L78",
        "manual/reference/command/mergeAllChunksOnShard.txt#L67-L70",
    )),
    KEY: Constraint(key_pattern, "Nonempty candidate pattern, dotted field names and key order", (
        "release/src/mongo/s/analyze_shard_key_cmd.idl#L309-L319",
        "release/src/mongo/s/shard_key_pattern_test.cpp#L80-L143",
        "manual/reference/command/analyzeShardKey.txt#L43-L61",
    )),
    BSON_NAME: Constraint(bson_name, "One of the 21 named BSON types", (
        "release/src/mongo/crypto/encryption_fields.idl#L118-L136",
        "manual/reference/bson-types.txt#L26-L34",
        "manual/includes/fact-bson-types.rst#L1-L112",
        "manual/core/queryable-encryption/qe-create-encryption-schema.txt#L68-L72",
    )),
    VIEW_ON: Constraint(view_source, "Nonempty source collection or view name", (
        "release/src/mongo/db/commands/create.idl#L125-L132",
        "release/src/mongo/db/coll_mod.idl#L141-L148",
        "manual/reference/command/create.txt#L295-L304",
        "manual/reference/command/collMod.txt#L256-L263",
        "manual/reference/limits.txt#L555-L564",
    )),
    TIME_META: Constraint(series_field, "Top-level field name, excluding _id for metadata", (
        "release/src/mongo/db/timeseries/timeseries.idl#L182-L200",
        "manual/reference/command/create.txt#L114-L130",
        "manual/includes/time-series/fact-meta-field-description.rst#L1-L6",
        "manual/reference/command/shardCollection.txt#L169-L201",
        "release/jstests/core/timeseries/timeseries_create.js#L178-L185",
    )),
    STORAGE: Constraint(engine_defaults, "Document under the wiredTiger storage engine name", (
        "release/src/mongo/db/catalog/collection_options.idl#L54-L64",
        "manual/reference/command/create.txt#L278-L293",
        "manual/reference/command/create.txt#L611-L626",
        "manual/reference/command/createIndexes.txt#L279-L296",
    )),
    GET_MORE: Constraint(collection_name, "Nonempty cursor collection or suffix of a bound namespace", (
        "release/src/mongo/db/query/getmore_command.idl#L51-L54",
        "manual/reference/command/getMore.txt#L68-L83",
        "manual/reference/limits.txt#L555-L573",
        "manual/reference/command/listCollections.txt#L258-L265",
        "manual/reference/command/bulkWrite.txt#L505-L512",
    )),
}
