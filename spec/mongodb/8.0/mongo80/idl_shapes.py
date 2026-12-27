"""Source-bounded input forms for release serializers declared as BSON any.

A shape only checks the outer BSON form and the explicitly named
value constraints. All other representations remain unresolved by
this table, even when a related serializer accepts the same value.
"""

from dataclasses import dataclass


@dataclass(frozen=True)
class Shape:
    checked: tuple[str, ...]
    outside: tuple[str, ...]
    evidence: tuple[str, ...]

    def accepts(self, key, value):
        if "any" in self.checked or key in self.checked:
            return True
        if key in self.outside:
            return False
        if "documents" in self.checked and type(value) is list:
            return all(type(item) is dict for item in value)
        if "localRole" in self.checked and type(value) is str and value:
            return True
        if "role" in self.checked and type(value) is dict:
            if "role" not in value or "db" not in value:
                return False
            if set(value) == {"role", "db"} and all(type(v) is str for v in value.values()):
                return all(value.values())
        if "limit" in self.checked and key in ("int", "long", "double"):
            if value not in (0, 1):
                return False
            return True if key in ("int", "long") else None
        if type(value) is str and value in ("asUserFragment", "unset") and value in self.checked:
            return True
        return None


def shape(checked, outside, *evidence):
    return Shape(tuple(checked.split()), tuple(outside.split()), evidence)


PUBLIC_FLAGS = ("allowDiskUse", "allowPartialResults", "awaitData", "noCursorTimeout",
                "returnKey", "showRecordId", "singleBatch", "tailable")


PARSERS = {
    "optionalBool": shape(
        "bool", "string object array bindata undefined objectid date null regex dbPointer javascript "
        "symbol timestamp limit",
        "release/src/mongo/db/basic_types.idl#L138-L148",
        "release/src/mongo/db/basic_types.idl#L118-L136",
        "release/src/mongo/idl/idl_test.cpp#L5363-L5411",
        "manual/reference/command/find.txt#L52-L73",
        "manual/reference/command/aggregate.txt#L48-L57",
    ),
    "IDLAnyType": shape(
        "any", "",
        "release/src/mongo/db/basic_types.idl#L345-L351",
        "release/src/mongo/idl/idl_test.cpp#L4597-L4628",
        "release/src/mongo/idl/generic_argument.idl#L126-L130",
        "release/src/mongo/idl/generic_argument.idl#L178-L183",
    ),
    "Comment": shape(
        "any", "",
        "release/src/mongo/db/query/query_settings/query_settings.idl#L61-L67",
        "release/src/mongo/db/query/query_settings/query_settings.idl#L98-L104",
        "manual/reference/command/setQuerySettings.txt#L238-L247",
    ),
    "indexHint": shape(
        "object string", "bindata",
        "release/src/mongo/db/query/hint.idl#L36-L44",
        "manual/reference/command/find.txt#L115-L124",
        "manual/reference/command/aggregate.txt#L174-L185",
        "manual/reference/command/count.txt#L118-L125",
        "manual/reference/command/distinct.txt#L104-L111",
        "manual/reference/command/update.txt#L252-L268",
        "manual/reference/command/delete.txt#L189-L203",
        "manual/reference/command/findAndModify.txt#L201-L211",
        "manual/reference/command/bulkWrite.txt#L181-L185",
    ),
    "aggregateCursor": shape(
        "object", "bindata",
        "release/src/mongo/db/pipeline/aggregate_command.idl#L57-L64",
        "release/src/mongo/db/pipeline/aggregate_command.idl#L239-L243",
        "manual/reference/command/aggregate.txt#L124-L141",
    ),
    "explainVerbosity": shape(
        "bool", "bindata",
        "release/src/mongo/db/pipeline/aggregate_command.idl#L65-L72",
        "release/src/mongo/db/pipeline/aggregate_command.idl#L230-L234",
        "manual/reference/command/aggregate.txt#L102-L112",
    ),
    "pipeline": shape(
        "documents", "bindata",
        "release/src/mongo/db/pipeline/aggregate_command.idl#L50-L56",
        "release/src/mongo/db/pipeline/aggregate_command.idl#L226-L229",
        "manual/reference/command/aggregate.txt#L94-L101",
    ),
    "update_modification": shape(
        "object documents", "bindata",
        "release/src/mongo/db/ops/write_ops.idl#L55-L63",
        "manual/reference/command/update.txt#L183-L203",
        "manual/reference/command/findAndModify.txt#L124-L144",
        "manual/reference/command/bulkWrite.txt#L153-L167",
        "release/src/mongo/db/commands/bulk_write.idl#L97-L105",
    ),
    "countLimit": shape(
        "int", "bindata",
        "release/src/mongo/db/query/count_command.idl#L44-L51",
        "release/src/mongo/db/query/count_command.idl#L78-L82",
        "manual/reference/command/count.txt#L102-L109",
    ),
    "multi_delete_bool": shape(
        "limit", "bindata",
        "release/src/mongo/db/ops/write_ops.idl#L45-L53",
        "release/src/mongo/db/ops/write_ops.idl#L336-L341",
        "manual/reference/command/delete.txt#L174-L183",
    ),
    "boolNoOpSerializer": shape(
        "bool", "bindata",
        "release/src/mongo/db/query/find_command.idl#L50-L56",
        "release/src/mongo/db/query/find_command.idl#L167-L172",
        "manual/reference/command/find.txt#L61-L72",
        "manual/reference/command/find.txt#L450-L459",
    ),
    "IndexHintSpecs": shape(
        "object documents", "bindata",
        "release/src/mongo/db/query/query_settings/query_settings.idl#L53-L60",
        "release/src/mongo/db/query/query_settings/query_settings.idl#L83-L94",
        "manual/reference/command/setQuerySettings.txt#L98-L145",
    ),
    "ReadConcernLogicalTime": shape(
        "timestamp", "bindata",
        "release/src/mongo/db/repl/read_concern.idl#L52-L59",
        "release/src/mongo/db/repl/read_concern.idl#L69-L83",
        "manual/reference/read-concern-snapshot.txt#L79-L98",
        "drivers/sessions/snapshot-sessions.md#L181-L197",
        "drivers/causal-consistency/causal-consistency.md#L135-L145",
    ),
    "optime": shape(
        "object", "bindata",
        "release/src/mongo/db/repl/replication_types.idl#L40-L47",
        "release/src/mongo/db/repl/read_concern.idl#L65-L74",
        "release/src/mongo/db/query/getmore_command.idl#L77-L81",
        "release/jstests/replsets/last_op_visible.js#L25-L30",
    ),
    "UserName": shape(
        "object", "int",
        "release/src/mongo/db/auth/auth_types.idl#L40-L48",
        "release/src/mongo/rpc/metadata/impersonated_user_metadata.idl#L36-L48",
    ),
    "RoleName": shape(
        "role", "int bindata",
        "release/src/mongo/db/auth/auth_types.idl#L49-L56",
        "release/src/mongo/rpc/metadata/impersonated_user_metadata.idl#L36-L48",
        "manual/includes/fact-roles-array-contents.rst#L15-L22",
    ),
    "RoleNameOrString": shape(
        "role localRole", "int bindata",
        "release/src/mongo/db/auth/auth_types.idl#L58-L65",
        "manual/includes/fact-roles-array-contents.rst#L3-L22",
        "release/jstests/auth/user_management_commands_edge_cases.js#L160-L187",
        "release/jstests/auth/user_management_commands_edge_cases.js#L213-L240",
    ),
    "mapReduceJavascriptCodeType": shape(
        "javascript string", "bindata bool",
        "release/src/mongo/db/commands/map_reduce.idl#L49-L57",
        "manual/reference/command/mapReduce.txt#L52-L65",
        "manual/reference/command/mapReduce.txt#L84-L121",
    ),
    "mapReduceJavascriptCodeNullPermittedType": shape(
        "javascript string null", "bindata bool",
        "release/src/mongo/db/commands/map_reduce.idl#L58-L66",
        "manual/reference/command/mapReduce.txt#L54-L65",
        "manual/reference/command/mapReduce.txt#L158-L168",
    ),
    "mapReduceOutOptionsType": shape(
        "object string", "bindata",
        "release/src/mongo/db/commands/map_reduce.idl#L40-L48",
        "manual/reference/command/mapReduce.txt#L122-L132",
        "manual/includes/parameters-map-reduce.rst#L120-L157",
    ),
    "mapReduceGlobalVariableScopeType": shape(
        "object", "bindata",
        "release/src/mongo/db/commands/map_reduce.idl#L67-L75",
        "manual/reference/command/mapReduce.txt#L158-L178",
    ),
    "ObjectOrUnset": shape(
        "object unset", "bindata null",
        "release/src/mongo/db/commands/profile.idl#L37-L45",
        "manual/reference/command/profile.txt#L145-L157",
    ),
    "ParsedPrivilegeFormat": shape(
        "bool asUserFragment", "bindata",
        "release/src/mongo/db/auth/user_management_commands_parser.idl#L62-L68",
        "release/src/mongo/db/commands/user_management_commands.idl#L382-L397",
        "manual/reference/command/rolesInfo.txt#L88-L98",
        "release/jstests/auth/role_management_commands_lib.js#L280-L299",
    ),
}
