"""Single-field write controls, with readbacks on both sides of a successful mutation."""

from copy import deepcopy

from . import bulk, fields
from .model import Model
from .operator_trials import WIRE, failure
from .option_pairs import cursor, monitored
from .terms import Binary, Contains, Long, Number, Step, ok, require


SUITE = "write-option-types"
ROWS = [{"_id": 1, "k": 9, "v": [0, 2]}, {"_id": 4, "k": 9, "v": [0, 2]}]
CONCERN = {"maxTimeMS": 30000, "writeConcern": {"w": 1}}
WRITE = {"ordered": True, **CONCERN}
SELECT = {"hint": "_id_", "collation": {"locale": "simple"}}
LET = {"let": {"selected": 1}}
BYPASS = {"bypassDocumentValidation": False}
FILTER = {"arrayFilters": [{"i": 0}]}
SORT = {"sort": {"_id": 1}}
CONSTANTS = {"nextValue": 10}
MODIFY = {"upsert": False, **SORT, **FILTER, **SELECT}
WRITES = ("insert", "update", "delete", "findAndModify", "bulkWrite")


def options():
    # Required fields and dependent statement options are supplied by command().
    for name, paths in (
        ("insert", ("documents", *WRITE, *BYPASS)),
        ("update", ("updates", *WRITE, *BYPASS, *LET)),
        ("delete", ("deletes", *WRITE, *LET)),
        ("findAndModify", ("query", "remove", "update", "new", "fields", *MODIFY, *CONCERN, *BYPASS, *LET)),
        ("bulkWrite", (*WRITE, *BYPASS, *LET, "errorsOnly", "cursor.batchSize",
                       "nsInfo[].ns", "nsInfo[].encryptionInformation")),
    ):
        for path in (*paths, "comment"):
            yield name, path
    for name, prefix, paths in (
        ("update", "updates", ("q", "u", "c", "multi", *MODIFY)),
        ("delete", "deletes", ("q", "limit", *SELECT)),
        ("bulkWrite", "ops", ("insert", "document", "update", "filter", "updateMods", "constants",
                              "multi", *FILTER, *SELECT, "delete")),
    ):
        for path in paths:
            yield name, prefix + "[]." + path


def operation(name, path):
    if name == "insert" or path in ("ops[].insert", "ops[].document", "nsInfo[].encryptionInformation"):
        return "insert"
    if name == "delete" or path in ("ops[].delete", "remove"):
        return "delete"
    return "update"


def command(name, path, collection, *, extra=False):
    """One statement. A second comment control acts on a disjoint identifier."""
    key = path.split(".")[-1]
    kind = operation(name, path)
    query = {"_id": 4 if extra else 1}
    change = {"$set": {"k": 10}}
    if key == "arrayFilters":
        change = {"$set": {"v.$[i]": 1}}
    elif key in ("c", "constants"):
        change = [{"$set": {"k": "$$nextValue"}}]
    if path == "let":
        query = {"$expr": {"$eq": ["$_id", "$$selected"]}}
    document = {"_id": 9 if extra else 7, "k": 11}
    options = {**WRITE, **BYPASS, **LET, **MODIFY, "multi": False, "c": CONSTANTS, "constants": CONSTANTS,
               "comment": {"source": 1, "tags": ["x", False]} if extra else "writer",
               "new": True, "fields": {"k": 1}, "errorsOnly": True}
    request = {name: collection}
    if name == "insert":
        request["documents"] = [document]
    elif name == "findAndModify":
        request["query"] = query
        if kind == "delete":
            request["remove"] = True
        else:
            request["update"] = change
    elif name == "bulkWrite":
        ns = "contract." + collection
        namespace = {"ns": ns}
        if path == "nsInfo[].encryptionInformation":
            namespace["encryptionInformation"] = {"type": 1, "schema": {ns: {"fields": []}}}
        request = {"bulkWrite": 1, "nsInfo": [namespace]}
        statement = {kind: 0}
        if kind == "insert":
            statement["document"] = document
        else:
            statement["filter"] = query
            if kind == "update":
                statement["updateMods"] = change
        if path.startswith("ops[].") and key not in statement:
            statement[key] = options[key]
        request["ops"] = [statement]
        if path == "cursor.batchSize":
            request["cursor"] = {"batchSize": 2}
    else:
        require(name in ("update", "delete"), "write statement")
        statement = {"q": query, **({"u": change} if name == "update" else {"limit": 1})}
        if "[]." in path and key not in statement:
            statement[key] = options[key]
        request[name + "s"] = [statement]
    if "." not in path and path not in request:
        request[path] = options[path]
    request["$db"] = "admin" if name == "bulkWrite" else "contract"
    return request


def malformed(request, path):
    """Change one leaf, even for an operation or namespace in an array."""
    copy = deepcopy(request)
    row = copy
    for key in path.split(".")[:-1]:
        row = row[key[:-2]][0] if key.endswith("[]") else row[key]
    key = path.split(".")[-1]
    require(key in row and len(fields.values(request, path)) == 1, "exactly one write option")
    row[key] = Binary(b"wrong")
    return copy


def bulk_reply(kind, errors_only):
    counters = {k: 0 for k in bulk.COUNTS}
    result = {"ok": Number(1), "idx": 0, "n": 1}
    absent = ["code", "errmsg", "upserted"]
    if kind == "update":
        counters.update(nMatched=1, nModified=1)
        result["nModified"] = 1
    else:
        counters["nInserted" if kind == "insert" else "nDeleted"] = 1
        absent.append("nModified")
    batch = [] if errors_only else [Contains(result, tuple(absent))]
    return ok(cursor=Contains({"id": Long(0), "ns": "admin.$cmd.bulkWrite", "firstBatch": batch}), **counters)


def success(name, path, rows, *, extra=False):
    kind = operation(name, path)
    index = 1 if extra else 0
    before = rows[index]
    if kind == "insert":
        rows.append({"_id": 9 if extra else 7, "k": 11})
        rows.sort(key=lambda row: row["_id"])
    elif kind == "delete":
        del rows[index]
    else:
        change = {"v": [1, 2]} if path.endswith("arrayFilters") else {"k": 10}
        rows[index] = {**before, **change}
    if name == "bulkWrite":
        return bulk_reply(kind, path == "errorsOnly")
    if name == "findAndModify":
        status = {"n": Number(1, True)}
        if kind == "update":
            status["updatedExisting"] = True
        value = rows[index] if path == "new" else before
        if path == "fields":
            value = {"_id": 1, "k": 9}
        return ok(lastErrorObject=Contains(status, ("upserted",)), value=value)
    if name == "update":
        return Contains({"ok": Number(1), "n": Number(1, True), "nModified": Number(1, True)},
                        ("upserted", "writeErrors", "writeConcernError"))
    return ok(n=Number(1, True))


def observe(collection, rows):
    request = {"find": collection, "sort": {"_id": 1}, "$db": "contract"}
    return Step((*WIRE, "option.write_state"), request, cursor(collection, list(rows)))


def history(name, path, *, driver):
    label = "write_type_" + name + "_" + path.replace("[]", "").replace(".", "_")
    collection = ("c_" if driver else "w_") + label
    m = Model(label, collection)
    m.issue({"insert": collection, "documents": ROWS, "ordered": True})
    rows = list(ROWS)
    valid = command(name, path, collection)
    rules = (*WIRE, "option." + name.lower())
    if path == "comment":
        other = command(name, path, collection, extra=True)
        m.steps.append(Step((*rules, "option.write_comment"), other, success(name, path, rows, extra=True)))
    else:
        m.steps.append(Step((*rules, "option.write_type"), malformed(valid, path), failure(None),
                            invalid_type=path))
    m.steps.append(observe(collection, rows))
    m.steps.append(Step(rules, valid, success(name, path, rows)))
    m.steps.append(observe(collection, rows))
    return m.finish()


def histories(*, driver):
    for name, path in options():
        wire = history(name, path, driver=driver)
        yield monitored(wire) if driver else wire
