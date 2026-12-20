"""Reviewed context for field rows in the pinned 8.0 manual.

An index row identifies a table by its header line. Subfields are resolved
against the syntax block, which may use a different nesting from the tables.
"""

from .terms import CollectionOf, Long, Ref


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

# Unabridged descriptions can explicitly allow additional forms. Keep
# the extracted label and line in the key so a change requires review.
REFINEMENTS = {
    ("aggregate", 86, "aggregate", "string"): ("string or integer one", "aggregate.source"),
    ("collStats", 91, "scale", "int"): ("number", "stats.collection_scale"),
    ("bulkWrite", 153, "ops[].updateMods", "document"): ("document or pipeline", "bulk.pipeline"),
    ("bulkWrite", 274, "writeConcern", "string"): ("document", "bulk.concern"),
}


def locate(command, table, line, symbol):
    pair = (command, table)
    if pair in OUTPUT:
        return "result", symbol
    if pair == ("getParameter", 62) and line == 102 and symbol is None:
        return "option", "<parameter>"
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
    if symbol == "sort" and command == "update":
        # The syntax at update.txt lines 59 through 74 places sort in updates[].
        return "option", "updates[].sort"
    if command == "addShardToZone" and symbol == "addShardtoZone":
        return "unresolved", symbol
    return "option", PARENTS.get(pair, "") + symbol


def values(doc, path):
    if not path:
        return []
    if path == "<parameter>":
        # The documented string is a dynamic field name. Its value is a marker.
        return [k for k in doc if k not in ("getParameter", "comment", "$db")]
    key, _, tail = path.partition(".")
    array = key.endswith("[]")
    key = key.removesuffix("[]")
    if type(doc) is not dict or key not in doc:
        return []
    items = doc[key] if array else [doc[key]]
    if not tail:
        return items
    return [v for item in items for v in values(item, tail)]


def compatible(label, value):
    """Check supported positive forms only. Unrecognized labels require review."""
    if label in ("any", "any type"):
        return True
    if label == "int, string, document":
        return type(value) in (int, Long, str, dict)
    if label in ("string", "namespace"):
        return type(value) in (str, CollectionOf)
    if label == "integer one":
        return type(value) in (int, Long) and value == 1
    if label in ("document", "object"):
        return type(value) is dict
    if label in ("boolean", "bool"):
        return type(value) is bool
    if label in ("integer", "int"):
        return type(value) in (int, Long)
    if label == "long":
        return type(value) in (Long, Ref)
    if label == "number":
        return type(value) in (int, Long, float)
    if label in ("positive integer", "non-negative integer"):
        return type(value) in (int, Long) and value >= (1 if label == "positive integer" else 0)
    if label == "pipeline":
        return type(value) is list and all(type(stage) is dict and len(stage) == 1
                                           and next(iter(stage)).startswith("$") for stage in value)
    if label in ("array", "document array"):
        return type(value) is list
    if label and " or " in label:
        results = [compatible(part, value) for part in label.split(" or ")]
        return True if True in results else None if None in results else False
    return None
