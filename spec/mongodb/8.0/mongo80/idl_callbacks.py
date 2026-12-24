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


BSON_NAME = "isValidBSONTypeName"
VIEW_ON = "create_command_validation::validateViewOnNotEmpty"
TIME_META = "validateTimeAndMetaField"
STORAGE = "collection_options_validation::validateStorageEngineOptions"
GET_MORE = "query_request_helper::validateGetMoreCollectionName"
CALLBACKS = {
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
