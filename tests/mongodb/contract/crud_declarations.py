"""Extract the published CRUD signatures, types and option lists without server observations."""

from collections import Counter
import re

from driver_scope import TERMS

SOURCE = "drivers/crud/crud.md"
BULK = "drivers/crud/bulk-write.md"
# Non-declarative examples in the same language. Include the entire interval in the guard.
EXAMPLES = {(SOURCE, 68, 70), (SOURCE, 905, 914), (SOURCE, 2498, 2514)}
OPEN = re.compile(r"(class|enum|interface) (\w+)(?: (implements|:) (\w+))? \{(\})?")
FIELD = re.compile(r"(\w+): (.+);")
METHOD = re.compile(r"(\w+)\((.*)\): (.+);")
OMIT = re.compile(r"type (\w+) = Omit<(\w+), (.+)>;")
DEPRECATED = re.compile(r"@deprecated (\d+\.\d+)")
INTRODUCED = re.compile(r"(?:@since MongoDB |only supported by MongoDB server versions )(\d+\.\d+)")
# The general CRUD and client bulk write texts reuse names with different fields.
TARGETS = ("Collection", "Database", "MongoClient")


def ensure(accepted, why):
    if not accepted:
        raise ValueError("review CRUD declaration " + why)


def blocks(source, text):
    start = tag = None
    skipped = set()
    lines = text.splitlines()
    for line, raw in enumerate(lines, 1):
        token = raw.strip()
        if not token.startswith("```"):
            continue
        if start is None:
            start, tag = line, token[3:]
            ensure(tag in ("typescript", "javascript"), f"fence {source}:{line}")
        else:
            ensure(token == "```", f"closing fence {source}:{line}")
            key = source, start, line
            if key in EXAMPLES:
                skipped.add(key)
                ensure(tag == "typescript" and not any(OPEN.fullmatch(s.strip()) for s in lines[start:line-1]),
                       f"example {start}")
            elif tag == "typescript":
                yield start, lines[start:line-1]
            start = tag = None
    ensure(start is None and skipped == {key for key in EXAMPLES if key[0] == source}, "example boundaries")


def typed(value):
    """Preserve unions, collection types, scalar widths and field optionality."""
    optional = value.startswith("Optional<")
    if optional:
        ensure(value.endswith(">"), value)
        value = value[9:-1]
    atom = r"(?:[A-Za-z]\w*(?:\[\])?|BSON value)"
    ensure(re.fullmatch(rf"(?:{atom}|(?:Iterable|Array)<{atom}>|Map<{atom}, {atom}>"
                        rf"|{atom} \| {atom}|\({atom} \| {atom}\))", value), value)
    return {"type": value, "optional": optional}


def attributes(notes):
    details = {}
    if notes:
        details["first"] = notes[0][0]
    markers = [i for i, text in notes if TERMS.search(text)]
    if markers:
        details["modalLines"] = markers
    if any("Defaults to true." in text for _, text in notes):
        details["default"] = True
    for term, key in ((DEPRECATED, "deprecated"), (INTRODUCED, "since")):
        values = {m[1] for _, line in notes if (m := term.search(line))}
        ensure(len(values) <= 1, "conflicting versions")
        if values:
            details[key] = values.pop()
    return details


def member(owner, text, line):
    if owner["kind"] == "enum":
        ensure(re.fullmatch(r"[A-Z_]+,?", text), f"enum {line}")
        return {"name": text.rstrip(","), "kind": "constant"}
    if m := METHOD.fullmatch(text):
        ensure(owner["name"] in TARGETS, f"method owner {line}")
        args = []
        for spec in m[2].split(", "):
            key, sep, value = spec.partition(": ")
            ensure(sep and re.fullmatch(r"\w+", key) and not any(a["name"] == key for a in args),
                   f"parameter {line}")
            args.append({"name": key, **typed(value)})
        ensure(args[-1]["name"] == "options" and args[-1]["optional"]
               and args[-1]["type"].endswith("Options"), f"options parameter {line}")
        return {"name": m[1], "kind": "method", "parameters": args, "result": typed(m[3])}
    m = FIELD.fullmatch(text)
    ensure(m and owner["name"] not in TARGETS, f"field {line}")
    return {"name": m[1], "kind": "field", **typed(m[2])}


def parse(source, text):
    for first, lines in blocks(source, text):
        owner, notes, comment = None, [], False
        for line, raw in enumerate(lines, first + 1):
            token = raw.strip()
            if not token:
                continue
            if comment or token.startswith("/*") or token.startswith("//"):
                comment = (comment or token.startswith("/*")) and not token.endswith("*/")
                notes.append((line, token))
                continue
            attr = attributes(notes)
            notes = []
            if m := OPEN.fullmatch(token):
                ensure(owner is None, f"nested type {line}")
                owner = {"source": source, "line": line, "kind": m[1], "name": m[2], **attr, "members": []}
                if m[3]:
                    owner["implements" if m[3] == "implements" else "extends"] = m[4]
                if m[5]:
                    owner["last"] = line
                    yield owner
                    owner = None
            elif token == "}":
                ensure(owner is not None, f"unexpected terminator {line}")
                if not owner["members"]:
                    ensure(owner["name"] == "WriteModel", f"empty type {line}")
                ensure(not attr.get("modalLines"), f"unbound requirement {line}")
                owner["last"] = line
                yield owner
                owner = None
            elif m := OMIT.fullmatch(token):
                ensure(owner is None, f"nested omission {line}")
                names = m[3].split(" | ")
                ensure(all(re.fullmatch(r"'\w+'", key) for key in names), f"omitted field {line}")
                yield {"source": source, "line": line, "kind": "omit", "name": m[1], **attr,
                       "from": m[2], "remove": [s[1:-1] for s in names], "members": [], "last": line}
            else:
                ensure(owner is not None, f"orphan {source}:{line}")
                item = member(owner, token, line)
                ensure(not any(f["name"] == item["name"] for f in owner["members"]), f"duplicate member {line}")
                owner["members"].append({"line": line, **item, **attr})
        ensure(owner is None and not comment and not notes, f"unfinished block {first}")


def extract(docs):
    rows = [r for source in (SOURCE, BULK) for r in parse(source, docs[source])]
    repeated = {key: n for key, n in Counter((r["source"], r["name"]) for r in rows).items() if n > 1}
    ensure(repeated == {(SOURCE, "Collection"): 3, (BULK, "BulkWriteResult"): 2}, "reopened types")
    for r in rows:
        if r["source"] == BULK and r["name"] == "BulkWriteResult":
            variant = "embedded" if [m["name"] for m in r["members"]] == ["verboseResults"] else "individual"
            r["variant"] = variant
        if r["kind"] == "omit":
            ensure(r["name"] == "FindOneOptions" and r["from"] == "FindOptions"
                   and r["remove"] == ["batchSize", "cursorType", "limit", "noCursorTimeout"], "findOne omissions")
        for f in r["members"]:
            gate = {"rawData": "8.2", "querySettings": "9.0"}.get(f["name"])
            ensure(f.get("since") == gate, f"server version {r['name']}.{f['name']}")
    ensure({r.get("variant") for r in rows} == {None, "embedded", "individual"}, "verbose result forms")
    return rows


# These are entry points for implementing each abstract operation, not an
# assertion that one C call implements every behavior of that operation.
ROUTES = {
    "Collection.aggregate": ("cursor", "collection_aggregate"),
    "Collection.count": ("command", "collection_read_command_with_opts"),
    "Collection.countDocuments": ("helper", "collection_count_documents"),
    "Collection.estimatedDocumentCount": ("helper", "collection_estimated_document_count"),
    "Collection.distinct": ("command", "collection_read_command_with_opts"),
    "Collection.find": ("cursor", "collection_find_with_opts"),
    "Collection.findOne": ("limit one", "collection_find_with_opts", "cursor_next"),
    "Collection.bulkWrite": ("builder", "collection_create_bulk_operation_with_opts", "bulk_operation_execute"),
    "Database.aggregate": ("cursor", "database_aggregate"),
    "MongoClient.bulkWrite": ("builder", "client_bulkwrite_new", "bulkwrite_execute"),
}
WRITES = {"insertOne": "insert_one", "insertMany": "insert_many", "updateOne": "update_one", "updateMany": "update_many",
          "deleteOne": "delete_one", "deleteMany": "delete_many", "replaceOne": "replace_one"}
MODELS = {"InsertOneModel": "insertOne", "UpdateOneModel": "updateOne", "UpdateManyModel": "updateMany",
          "DeleteOneModel": "deleteOne", "DeleteManyModel": "deleteMany", "ReplaceOneModel": "replaceOne"}
for name, fn in WRITES.items():
    ROUTES["Collection." + name] = ("helper", "collection_" + fn)
for name in ("findOneAndDelete", "findOneAndReplace", "findOneAndUpdate"):
    ROUTES["Collection." + name] = ("shared", "collection_find_and_modify_with_opts")
for name in MODELS.values():
    append = "insert" if name == "insertOne" else WRITES[name].replace("delete", "remove")
    ROUTES["Collection.WriteModel." + name] = ("builder", "bulk_operation_" + append + "_with_opts")
    ROUTES["MongoClient.WriteModel." + name] = ("builder", "bulkwrite_append_" + name.lower())


def option(field, key):
    from mongo80 import crud_surface as surface
    if key == "Collection.count" and field["name"] == "querySettings":
        # CountOptions is shared. The server version only applies to countDocuments.
        state = surface.EXCLUDED
    elif field.get("since") in ("9.0", "8.2"):
        state = surface.NEWER
    elif key == "Collection.updateMany" and field["name"] == "sort":
        state = surface.REJECT
    elif "deprecated" in field:
        state = surface.DEPRECATED
    else:
        state = surface.PUBLIC
    return {**field, "state": state}


def properties(rows, source, name):
    entry, = [r for r in rows if r["source"] == source and r["name"] == name]
    if entry["kind"] != "omit":
        return entry["members"]
    fields = properties(rows, source, entry["from"])
    ensure(set(entry["remove"]) <= {f["name"] for f in fields}, "omission outside the base type")
    return [f for f in fields if f["name"] not in entry["remove"]]


def bind(rows, functions):
    from mongo80 import crud_surface as surface
    symbols = {f["name"]: f for f in functions}
    ensure(len(symbols) == len(functions), "duplicate C signature")
    result = []

    def emit(row, receiver, operation, line, parameters, options):
        key = surface.binding_key(receiver, operation)
        ensure(key in ROUTES, key)
        route, *names = ROUTES[key]
        c = []
        for name in names:
            symbol = "mongoc_" + name
            ensure(symbol in symbols, "C binding " + symbol)
            entry = symbols[symbol]
            c.append({k: entry[k] for k in ("name", "header", "line")})
        result.append({"source": row["source"], "line": line, "receiver": receiver, "operation": operation,
                       "parameters": parameters, "options": [option(field, key) for field in options],
                       "route": route, "c": c})

    for row in rows:
        if row.get("implements") == "WriteModel":
            owner = "Collection" if row["source"] == SOURCE else "MongoClient"
            emit(row, owner + ".WriteModel", MODELS[row["name"]], row["line"],
                 [f for f in row["members"] if not f["optional"]], [f for f in row["members"] if f["optional"]])
        for item in row["members"]:
            if item["kind"] != "method":
                continue
            *required, opts = item["parameters"]
            ensure(not any(p["optional"] for p in required), "optional positional parameter")
            fields = properties(rows, row["source"], opts["type"])
            ensure(all(f["kind"] == "field" and (f["optional"] or
                       (f["name"] == "ordered" and f.get("default") is True)) for f in fields),
                   "unknown default of non-optional parameter")
            emit(row, row["name"], item["name"], item["line"], required, fields)
            result[-1].update(optionType=opts["type"], result=item["result"])
            if item.get("deprecated"):
                result[-1]["deprecated"] = item["deprecated"]
    table = surface.index(result)
    ensure(table.keys() == ROUTES.keys(), "unaccounted binding")
    return result


def summarize(rows, bindings, inputs, plans=None):
    from mongo80 import crud_pairs, crud_surface as surface
    table = surface.index(bindings)
    comparisons = crud_pairs.summary(table, plans) if plans is not None else {}
    observed = {key: Counter() for key in table}
    examples = Counter()
    for case in inputs:
        for key, options in surface.final_call(table, case):
            examples[key] += 1
            observed[key].update(options)
    status = Counter()
    lines = []
    for key, entry in table.items():
        states = Counter(f["state"] for f in entry["options"])
        status.update(states)
        eligible = {f["name"] for f in entry["options"] if f["state"] in (surface.PUBLIC, surface.DEPRECATED)}
        rejected = {f["name"] for f in entry["options"] if f["state"] == surface.REJECT}
        negative = rejected.intersection(comparisons.get(key, []))
        paired = set(comparisons.get(key, [])) - negative
        ensure(paired <= eligible, "positive and deprecated input pairs")
        lines.append({"method": key, "line": entry["line"], "source": entry["source"], "route": entry["route"],
                      "paired": sorted(paired), "unpaired": sorted(eligible - paired), "negative": sorted(negative),
                      "symbols": [c["name"] for c in entry["c"]], "model": ".WriteModel." in key,
                      "states": dict(states), "examples": examples[key], "submitted": dict(sorted(observed[key].items()))})
    members = [m for r in rows for m in r["members"]]
    return {"declarations": len(rows), "members": dict(Counter(m["kind"] for m in members)),
            "modalLines": sum(len(item.get("modalLines", [])) for item in [*rows, *members]),
            "options": dict(status), "programs": len(inputs), "bindings": lines}


def markdown(data):
    from mongo80 import crud_surface as surface
    from driver_scope import REVISION
    names = data["members"]
    yield "### CRUD driver signatures"
    yield ""
    yield (f"Two [source files](inventory/crud_declarations.jsonl) contribute {names['method']} method signatures, "
           f"{names['field']} fields and {names['constant']} enum values. Their declaration comments contain "
           f"{data['modalLines']} lines with uppercase modal terms outside the prose scan.")
    yield ""
    yield (f"The [bindings](inventory/crud_bindings.jsonl) count an option separately for each receiver and method "
           f"or write model. Later-version options and the updateMany sort error are separate. "
           f"Submitted counts distinct option names in the final operations of {data['programs']} "
           "[published programs](inventory/crud_programs.jsonl), including their nested models. "
           "This column omits other programs and contains no execution verdicts. "
           "A C route may require additional arguments or a generic command.")
    yield ""
    paired = sum(len(row["paired"]) for row in data["bindings"])
    options = data["options"]
    total = options[surface.PUBLIC] + options[surface.DEPRECATED]
    yield (f"Paired counts {paired} of {total} current or deprecated option positions with a separate "
           "[set and omit control](mongo80/crud_pairs.py) in `crud-arguments`. Deprecated inputs can require "
           "rejection. The counts describe scheduled checks. See the audit for results.")
    if any(row["negative"] for row in data["bindings"]):
        yield "The separate updateMany sort contrast includes a required server error and raw command controls."
    yield ""
    yield ("The excluded querySettings position is shared through CountOptions. Only countDocuments can use it "
           "on a later server. All application commands in these pairs exclude rawData and any declared "
           "querySettings field.")
    yield ""
    yield "| Declaration | Current | Deprecated | Later | Excluded | Error | Submitted | Paired | C route |"
    yield "|---|---:|---:|---:|---:|---:|---:|---:|---|"
    for row in data["bindings"]:
        url = "https://github.com/mongodb/specifications/blob/" + REVISION + "/source/" + row["source"][8:]
        label = "[`" + row["method"] + "`](" + url + "#L" + str(row["line"]) + ")"
        counts = [row["states"].get(key, 0) for key in (surface.PUBLIC, surface.DEPRECATED,
                                                        surface.NEWER, surface.EXCLUDED, surface.REJECT)]
        symbols = ", ".join("`" + s + "`" for s in row["symbols"])
        yield ("| " + label + " | " + " | ".join(map(str, counts))
               + f" | {len(row['submitted'])} | {len(row['paired'])} | {symbols} |")
    yield ""
