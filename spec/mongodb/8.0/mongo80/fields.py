"""Reviewed context for field rows in the pinned 8.0 manual.

An index row identifies a table by its header line. Subfields are resolved
against the syntax block, which may use a different nesting from the tables.
"""

from . import numeric_order
from .terms import Code, CollectionOf, Decimal128, FreshPassword, Kind, Long, Ref, RepeatedText


# Tables of reply fields, including nested reply objects.
OUTPUT = {
    ("balancerCollectionStatus", 107), ("balancerStatus", 71), ("bulkWrite", 291),
    ("checkMetadataConsistency", 148), ("dbHash", 131), ("find", 336),
    ("findAndModify", 244), ("findAndModify", 276), ("fsyncUnlock", 76),
    ("getDefaultRWConcern", 100), ("getMore", 175), ("getShardMap", 60),
    ("listCollections", 182), ("listIndexes", 131), ("listShards", 105),
    ("lockInfo", 242), ("removeShard", 215), ("removeShard", 257),
    ("replSetGetConfig", 190), ("replSetGetStatus", 1132), ("rotateCertificates", 84),
    ("startSession", 104), ("top", 78),
}

# Parent paths for tables dedicated to an element of a command array or object.
PARENTS = {
    ("createIndexes", 167): "indexes[].",
    ("delete", 164): "deletes[].",
    ("shardCollection", 180): "timeseries.",
    ("update", 171): "updates[].",
}

# Direct includes can share the same header number on different pages.
# Anchor each by both source files and both positions. A shell helper's
# argument names alone cannot establish the raw command envelope.
RESTRICTIONS = "manual/includes/fact-auth-restrictions-array-contents.rst"
DEFINITION = "manual/includes/atlas-search-commands/search-index-definition-fields.rst"
CHARACTERISTICS = "manual/includes/analyzeShardKey-keyCharacteristics.rst"
INCLUDED = {
    ("createRole", 122, RESTRICTIONS, 9): ("option", "authenticationRestrictions[]."),
    ("updateRole", 141, RESTRICTIONS, 9): ("option", "authenticationRestrictions[]."),
    ("createUser", 180, RESTRICTIONS, 9): ("option", "authenticationRestrictions[]."),
    ("updateUser", 180, RESTRICTIONS, 9): ("option", "authenticationRestrictions[]."),
    ("createSearchIndexes", 110, DEFINITION, 29): ("option", "indexes[].definition."),
    ("updateSearchIndex", 98, DEFINITION, 29): ("option", "definition."),
    ("analyzeShardKey", 61, "manual/includes/analyzeShardKey-command-fields.rst", 5): ("helper", ""),
    ("analyzeShardKey", 147, CHARACTERISTICS, 30): ("result", "keyCharacteristics."),
    ("analyzeShardKey", 159, "manual/includes/analyzeShardKey-readWriteDistribution-read.rst", 5):
        ("result", "readDistribution."),
    ("analyzeShardKey", 164, "manual/includes/analyzeShardKey-readWriteDistribution-write.rst", 5):
        ("result", "writeDistribution."),
}


def included(key, line, symbol):
    if key not in INCLUDED or not symbol:
        raise ValueError(f"unreviewed included field at {key} line {line}")
    role, prefix = INCLUDED[key]
    command, directive, source, _ = key
    evidence = [f"manual/reference/command/{command}.txt#L{directive}", f"{source}#L{line}"]
    path = symbol.replace("[n]", "[]")
    if source == CHARACTERISTICS and line == 129 and symbol == "monotoncity.type":
        path = "monotonicity.type"
        evidence.append(f"{source}#L19-L22")
    if source == CHARACTERISTICS and line == 105:
        evidence.append(f"{source}#L105-L106")
    info = {"source": source, "sourceCell": symbol, "evidence": evidence}
    if source == RESTRICTIONS:
        info["effectiveType"] = "array of strings"
        evidence.append(f"{source}#L13-L28")
    if source == DEFINITION and symbol in ("storedSource", "synonyms"):
        info["effectiveType"] = "boolean or document" if symbol == "storedSource" else "array"
        info["typeRule"] = "search.definition"
        evidence.append(f"{source}#L87-L114")
    if role == "helper":
        info["status"] = "helper only"
    return role, prefix + path, info

# Unabridged descriptions can explicitly allow additional forms. Keep
# the extracted label and line in the key so a change requires review.
REFINEMENTS = {
    ("cloneCollectionAsCapped", 66, "cloneCollectionAsCapped", None): ("string", "capped.clone"),
    ("cloneCollectionAsCapped", 69, "toCollection", None): ("string", "capped.clone"),
    ("cloneCollectionAsCapped", 76, "size", None): ("number", "capped.clone"),
    ("cloneCollectionAsCapped", 79, "writeConcern", None): ("document", "capped.clone"),
    ("cloneCollectionAsCapped", 85, "comment", None): ("any", "capped.clone"),
    ("convertToCapped", 68, "convertToCapped", None): ("string", "capped.convert"),
    ("convertToCapped", 71, "size", None): ("number", "capped.convert"),
    ("convertToCapped", 74, "writeConcern", None): ("document", "capped.convert"),
    ("convertToCapped", 80, "comment", None): ("any", "capped.convert"),
    ("create", 318, "collation", None): ("document", "collation.collection"),
    ("currentOp", 74, "$ownOps", None): ("boolean", "backup.filter"),
    ("currentOp", 83, "$all", None): ("boolean", "backup.all"),
    ("currentOp", 90, "<filter>", None): ("document", "backup.filter"),
    ("currentOp", 95, "comment", None): ("any", "backup.filter"),
    ("dbStats", 65, "dbStats", None): ("integer one", "stats.database"),
    ("dbStats", 68, "scale", None): ("number", "stats.database_scale"),
    ("dbStats", 83, "freeStorage", None): ("zero or one", "stats.free"),
    ("drop", 66, "drop", None): ("string", "catalog.drop"),
    ("drop", 69, "writeConcern", None): ("document", "catalog.drop"),
    ("drop", 77, "comment", None): ("any", "catalog.drop"),
    ("dropDatabase", 63, "writeConcern", None): ("document", "catalog.drop_database"),
    ("dropDatabase", 85, "comment", None): ("any", "catalog.drop_database"),
    ("find", 166, "maxTimeMS", "non-negative integer"): ("non-negative integral number", "option.time_allowed"),
    ("moveRange", 80, "min", "key"): ("document", "migration.range"),
    ("moveRange", 98, "max", "key"): ("document", "migration.range"),
    ("reIndex", 74, "reIndex", None): ("string", "maint.rebuild"),
    ("replSetReconfig", 66, "force", None): ("boolean", "topology.reconfigure"),
    ("replSetReconfig", 78, "maxTimeMS", None): ("integer", "topology.reconfigure"),
    ("rolesInfo", 88, "showPrivileges", "boolean"): ("boolean or asUserFragment", "role.fragment"),
    ("shutdown", 61, "shutdown", None): ("integer one", "stop.clean"),
    ("shutdown", 67, "force", None): ("boolean", "stop.options"),
    ("shutdown", 80, "timeoutSecs", None): ("integer", "stop.options"),
    ("shutdown", 92, "comment", None): ("any", "stop.options"),
    ("usersInfo", 64, "usersInfo", "various"): ("user selector", "user.info"),
    ("aggregate", 86, "aggregate", "string"): ("string or integer one", "aggregate.source"),
    ("checkMetadataConsistency", 96, "checkMetadataConsistency", "integer or string"):
        ("string or integer one", "diagnostic.scope"),
    ("collStats", 91, "scale", "int"): ("number", "stats.collection_scale"),
    ("bulkWrite", 153, "ops[].updateMods", "document"): ("document or pipeline", "bulk.pipeline"),
    ("bulkWrite", 181, "ops[].hint", "document"): ("document or string", "bulk.hint"),
    ("bulkWrite", 243, "comment", "string"): ("any", "bulk.comment"),
    ("bulkWrite", 274, "writeConcern", "string"): ("document", "bulk.concern"),
    ("mapReduce", 158, "finalize", "javascript or string"): ("javascript or string or null", "map.null"),
    ("profile", 145, "filter", "object"): ("object or unset", "profile.unset"),
    ("updateZoneKeyRange", 102, "zone", "string"): ("string or null", "zone.unbind"),
}

# The index extracts a single literal name from simple table cells. Bind
# placeholders and examples to the syntax in the same locked source page.
# Keys include the header, row and original extracted cell to detect drift.
# Entries contain the role, path, optional argument form and evidence lines.
ROW_REVIEWS = {
    ("createSearchIndexes", 65, 80, "indexes.name"): ("option", "indexes[].name", None, "L40-L52", "L75-L88"),
    ("createSearchIndexes", 65, 90, "indexes.type"): ("option", "indexes[].type", None, "L40-L52", "L90-L93"),
    ("createSearchIndexes", 65, 95, "indexes.definition"): (
        "option", "indexes[].definition", None, "L40-L52", "L95-L100"),
    ("getParameter", 62, 102, None): ("option", "<parameter>", None, "L102-L106"),
    ("getClusterParameter", 61, 65, None): ("argument", "getClusterParameter", None, "L39-L74"),
    ("currentOp", 71, 90, None): ("option", "<filter>", None, "L90-L93", "L161-L212"),
    ("addShardToZone", 66, 72, "addShardtoZone"): (
        "argument", "addShardToZone", None, "L19", "L43-L55", "L72-L78"),
    ("usersInfo", 132, 136, None): ("variant", "usersInfo", "database", "L136-L142"),
    ("usersInfo", 132, 144, None): ("variant", "usersInfo", "username", "L144-L150"),
    ("usersInfo", 132, 152, None): ("variant", "usersInfo", "qualified", "L152-L154"),
    ("usersInfo", 132, 156, None): ("variant", "usersInfo", "list", "L156-L159"),
    ("usersInfo", 132, 161, None): ("variant", "usersInfo", "all_databases", "L161-L163", "L297"),
}


def user_form(value):
    def qualified(item):
        return (type(item) is dict and set(item) == {"user", "db"}
                and all(type(v) is str for v in item.values()))

    if type(value) in (int, Long) and value == 1:
        return "database"
    if type(value) is str:
        return "username"
    if qualified(value):
        return "qualified"
    if type(value) is list and value and (all(qualified(v) for v in value)
                                         or all(type(v) is str for v in value)):
        return "list"
    if type(value) is dict and set(value) == {"forAllDBs"} and value["forAllDBs"] is True:
        return "all_databases"
    return None


def locate(command, table, line, symbol):
    pair = (command, table)
    if pair in OUTPUT:
        return "result", symbol
    if reviewed := ROW_REVIEWS.get((command, table, line, symbol)):
        return reviewed[:2]
    if pair == ("bulkWrite", 123):
        # reference/command/bulkWrite.txt lines 48 through 109.
        if line == 263:
            return "option", "cursor.batchSize"
        if line < 205:
            return "option", "ops[]." + symbol
        if line <= 212:
            return "option", "nsInfo[]." + symbol
    if symbol is None or pair == ("usersInfo", 132):
        return "unresolved", None
    if symbol == command:
        return "argument", symbol
    if pair == ("setQuerySettings", 156):
        # Both command syntaxes nest these fields in settings. A single
        # indexHints document may omit the enclosing array (lines 98-145).
        return "option", "settings." + symbol.replace("indexHints.", "indexHints[].")
    if symbol == "sort" and command == "update":
        # The syntax at update.txt lines 59 through 74 places sort in updates[].
        return "option", "updates[].sort"
    return "option", PARENTS.get(pair, "") + symbol


def omitted_find_document(step, path):
    """A release-only null control supplies no manual document witness."""
    return (step.command == "find" and "declaration.find_omission" in step.rules
            and path in ("filter", "sort", "projection", "min", "max", "collation")
            and path in step.request and step.request[path] is None)


def values(doc, path):
    if not path:
        return []
    if path == "<parameter>":
        # The documented string is a dynamic field name. Its value is a marker.
        metadata = {"getParameter", "comment", "apiVersion", "apiStrict", "apiDeprecationErrors",
                    "lsid", "maxTimeMS", "readConcern", "writeConcern"}
        return [k for k in doc if not k.startswith("$") and k not in metadata]
    if path == "<filter>":
        # Include the client selector from the release's worker thread example.
        predicates = {"waitingForLock", "$or", "active", "numYields", "secs_running", "ns", "op", "client"}
        selection = {k: v for k, v in doc.items() if k in predicates}
        return [selection] if selection else []
    key, _, tail = path.partition(".")
    array = key.endswith("[]")
    key = key.removesuffix("[]")
    if type(doc) is not dict or key not in doc:
        return []
    items = doc[key] if array else [doc[key]]
    if key == "indexHints" and array and type(items) is dict:
        items = [items]
    if array and type(items) is not list:
        # A mistyped container has no nested fields to credit or reject.
        return []
    if not tail:
        return items
    return [v for item in items for v in values(item, tail)]


def compatible(label, value):
    """Check supported positive forms only. Unrecognized labels require review."""
    if label in ("any", "any type", "bson type"):
        return True
    if value == Ref("member") or (type(value) is Ref and value.kind is Kind.STRING
                                  and value.name in ("configConnection", "dataConnection", "dataMember",
                                                     "primary", "left", "right", "host0", "host1", "host2",
                                                     "discoveryHost0", "discoveryHost1",
                                                     "discoveryHost2", "discoveryHost3")):
        # These are typed private endpoints. Validation checks the profile,
        # election schedule and bindings separately.
        return label == "string"
    if type(value) in (FreshPassword, RepeatedText):
        return label == "string"
    if type(value) is Ref and value.kind is Kind.HEX:
        return label in ("string", "document or string")
    if label == "int, string, document":
        return type(value) in (int, Long, str, dict)
    if label == "string, document, array,  or integer":
        return type(value) in (str, dict, list, int, Long)
    if label in ("string", "namespace"):
        return type(value) in (str, CollectionOf)
    if label == "javascript":
        return type(value) is Code and value.scope is None
    if label == "integer one":
        return type(value) in (int, Long) and value == 1
    if label == "zero or one":
        return type(value) in (int, Long) and value in (0, 1)
    if label == "user selector":
        return user_form(value) is not None
    if label in ("document", "object"):
        return type(value) is dict
    if label == "unset":
        return value == "unset"
    if label == "null":
        return value is None
    if label == "double":
        return type(value) is float
    if label == "boolean or asUserFragment":
        return type(value) is bool or (type(value) is str and value == "asUserFragment")
    if label in ("boolean", "bool"):
        return type(value) is bool
    if label in ("integer", "int"):
        return type(value) in (int, Long)
    if label == "non-negative integral number":
        # The command's upper bound is a separate constraint on a valid numeric input.
        if type(value) is Decimal128:
            ordered, exact = numeric_order.key(value)
            return bool(ordered) and exact.is_finite() and exact >= 0 and exact == exact.to_integral_value()
        return (type(value) in (int, Long) or type(value) is float and value.is_integer()) and value >= 0
    if label == "long":
        return type(value) in (Long, Ref)
    if label == "number":
        return type(value) in (int, Long, float) or type(value) is Ref and value.kind is Kind.INTEGER
    if label in ("positive integer", "non-negative integer"):
        return type(value) in (int, Long) and value >= (1 if label == "positive integer" else 0)
    if label == "pipeline":
        return type(value) is list and all(type(stage) is dict and len(stage) == 1
                                           and next(iter(stage)).startswith("$") for stage in value)
    if label in ("array", "document array"):
        return type(value) is list
    if label == "array of strings":
        return type(value) is list and all(type(v) is str for v in value)
    if label and " or " in label:
        results = [compatible(part, value) for part in label.split(" or ")]
        return True if True in results else None if None in results else False
    return None
