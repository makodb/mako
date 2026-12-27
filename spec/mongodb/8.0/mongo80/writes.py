"""Sequential acknowledged writes over a collection keyed by int32 _id."""

from copy import deepcopy

from . import collation, current_date, filtered, fulltext, projection, write_paths
from .array_updates import ARRAY, compile_change
from .bson_types import comparison_key
from .expressions import bindings, selector as expression_selector
from .query import fields, literal, order, simple
from .reshape import transform
from .terms import (Bag, Binary, BsonLimit, Code, Contains, DBPointer, Decimal128, Kind, Long, Millis, Number,
                    ObjectId, Regex, RepeatedText, Symbol, Timestamp, Undefined, fail, ok, require, same_pattern)


def stored_key(name, root):
    """Small literal name domain. Command, path and modifier syntax stay separate."""
    if type(name) is str:
        if name == "$a" or not root and name in ("$b", "$db"):
            return
        if "." in name:
            parts = name.split(".")
            require(len(parts) <= 255 and all(p.isascii() and p.isidentifier() for p in parts),
                    "simple dotted storage key")
            return
    simple(name)


def validate(value, *, stored=False, root=True):
    if type(value) is dict:
        if stored and not root and tuple(value) == ("$ref", "$id", "$db"):
            require(all(type(v) is str and v and "\0" not in v for v in value.values()),
                    "ordered DBRef with string identity")
            return
        for key, item in value.items():
            if stored:
                stored_key(key, root)
            else:
                simple(key)
            validate(item, stored=stored, root=False)
    elif type(value) is list:
        for item in value:
            validate(item, stored=stored, root=False)
    elif type(value) is Code:
        validate(value.scope)
    elif type(value) is ObjectId:
        require(len(value.data) == 12, "ObjectId length")
    elif type(value) is Binary:
        require(type(value.data) is bytes and type(value.subtype) is int
                and (value.subtype in (0, 1, 2, 9) or value.subtype in (3, 4, 5, 255) and len(value.data) == 16),
                "generic, function, old or vector binary, or 16 bytes under subtype 3, 4, 5 or 255")
    elif type(value) is Millis:
        require(-(2**63) <= value.value < 2**63, "datetime range")
    elif type(value) is Timestamp:
        require(value.value != 0, "nonzero timestamp to avoid automatic initialization")
    elif value is not None and type(value) not in (float, Long, Decimal128, BsonLimit, Regex, RepeatedText,
                                                 Undefined, DBPointer, Symbol):
        literal(value)


def write_error(index, code):
    return Contains({"index": Number(index, True), "code": Number(code, True),
                     "errmsg": Kind.NONEMPTY})


def insert(data, request, rules, reject=None):
    fields(request, ["insert", "documents"], ["ordered"])
    docs = request["documents"]
    ordered = request.get("ordered", True)
    require(type(docs) is list and docs and type(ordered) is bool, "nonempty acknowledged insert")
    for row in docs:
        require(type(row) is dict and type(row.get("_id")) is int, "explicit int32 _id required")
        validate(row, stored=True)
    rules.add("insert.batch")
    existing = set(data)
    errors = []
    n = 0
    for index, row in enumerate(docs):
        duplicate = row["_id"] in data
        violation = reject(row) if reject and not duplicate else None
        code = 11000 if duplicate else violation.code if violation else None
        if code:
            require(ordered or row["_id"] in existing, "unordered conflicting insertions")
            if duplicate:
                rules.add("insert.ordered" if ordered else "insert.unordered")
            errors.append(write_error(index, code))
            if ordered:
                break
        else:
            data[row["_id"]] = deepcopy(row)
            n += 1
    if errors:
        return Contains({"ok": Number(1), "n": Number(n, True), "writeErrors": errors},
                        ("writeConcernError",))
    return ok(n=Number(n, True))


MODIFIERS = {
    "$set": "modify.set", "$inc": "modify.inc", "$unset": "modify.unset",
    "$mul": "modify.mul", "$min": "modify.extrema", "$max": "modify.extrema",
    "$bit": "modify.bit", "$rename": "modify.rename", "$setOnInsert": "modify.initial",
}


def modifications(update, rules, selector, filters, mode=None):
    require(type(update) is dict and update, "expected modifiers")
    if filtered.active(update):
        return filtered.change(update, filters, rules, mode, modifications)
    if (len(update) == 1 and next(iter(update)) in MODIFIERS.keys() | ARRAY | {"$currentDate"}
            and next(iter(update.values())) == {} and filters is None):
        rules.add("modify.empty")
        return lambda row, inserting=False: deepcopy(row)
    if "$currentDate" in update:
        require(filters is None, "no current date array filters")
        return current_date.compile_change(update, rules)
    if filters is not None or any(k in ARRAY or (type(v) is dict and any("." in p for p in v))
                                  for k, v in update.items()):
        return compile_change(update, selector, filters, rules)
    changed = set()
    for name, args in update.items():
        require(name in MODIFIERS, f"unsupported modifier {name}")
        require(type(args) is dict and args, "nonempty modifier document")
        rules.add(MODIFIERS[name])
        for key, value in args.items():
            simple(key)
            require(key not in changed and key != "_id", "conflicting or immutable field")
            changed.add(key)
            if name in ("$inc", "$mul"):
                require(type(value) is int, "int32 amounts only")
            if name == "$rename":
                simple(value)
                require(value != "_id" and value not in changed, "conflicting rename")
                changed.add(value)
            if name in ("$min", "$max"):
                require(type(value) is not list, "scalar extrema")
                comparison_key(value)
                validate(value)
            elif name in ("$set", "$setOnInsert"):
                validate(value)
            elif name == "$bit":
                require(type(value) is dict and len(value) == 1, "one bitwise operator")
                mode, mask = next(iter(value.items()))
                require(mode in ("and", "or", "xor") and type(mask) is int, "integer mask")
                literal(mask)
            else:
                literal(value)

    def apply(row, inserting=False):
        result = deepcopy(row)
        for name, args in update.items():
            for key, value in args.items():
                if name in ("$min", "$max"):
                    current = row.get(key, value)
                    require(type(current) is not list, "scalar extrema")
                    if type(current) is not int or type(value) is not int:
                        rules.add("modify.bson_order")
                    pick = min if name == "$min" else max
                    result[key] = pick(current, value, key=comparison_key)
                elif name in ("$inc", "$mul"):
                    current = row.get(key, 0)
                    require(type(current) is int, "int32 target required")
                    result[key] = literal(current + value if name == "$inc" else current * value)
                elif name == "$bit":
                    mode, mask = next(iter(value.items()))
                    current = row.get(key)
                    require(type(current) is int, "bitwise target must be int32")
                    result[key] = {"and": current & mask, "or": current | mask,
                                   "xor": current ^ mask}[mode]
                elif name == "$rename":
                    if key in result:
                        result[value] = result.pop(key)
                elif name == "$unset":
                    result.pop(key, None)
                elif name == "$set" or (name == "$setOnInsert" and inserting):
                    result[key] = deepcopy(value)
        return result

    return apply


def choose(data, selector, spec, multi, rules, scope=None, mode=None, *, upsert=False):
    expression = None if upsert else expression_selector(rules, "write.expression", scope)
    match = collation.matcher(selector, rules, mode, expression=expression)
    selected = [row for row in data.values() if match(row)]
    if spec is not None:
        require(not multi, "sort cannot be used with multi")
        # A write over integral keys can prove uniqueness from the preimage.
        # order() still rejects duplicate sort keys before selecting a row.
        selected = order(selected, spec, rules, mode, allow_unique=not mode)[:1]
    require(multi or len(selected) <= 1, "single update requires unique selection")
    return selected


def pipeline(stages, rules, scope):
    require(type(stages) is list and stages, "nonempty update pipeline")
    allowed = {"$addFields", "$set", "$project", "$unset", "$replaceRoot", "$replaceWith"}
    for stage in stages:
        require(type(stage) is dict and len(stage) == 1 and next(iter(stage)) in allowed,
                "unavailable update stage")
    rules.add("write.pipeline")

    def apply(row, inserting=False):
        output = [row]
        for stage in stages:
            name, arg = next(iter(stage.items()))
            output = transform(output, name, arg, rules, scope)
            rules.add("stage." + name[1:].lower())
        [doc] = output
        if "_id" not in doc and not inserting:
            # The final update replaces an existing row. An intermediate
            # $replaceRoot can drop its key without changing its identity.
            doc = {"_id": row["_id"], **doc}
        validate(doc, stored=True)
        require(type(doc.get("_id")) is int and doc["_id"] == row["_id"], "preserve identifier")
        return deepcopy(doc)

    return apply


def variables(request, rules):
    if "let" not in request:
        return {}
    rules.add("write.variables")
    return bindings(request["let"], None, rules, {})


def replace(doc, rules, rule="update.replace"):
    require(type(doc) is dict and not any(type(k) is str and k.startswith("$") for k in doc),
            "replacement without top-level operators")
    validate(doc, stored=True)
    require("_id" not in doc or type(doc["_id"]) is int, "unsupported replacement id")
    rules.add(rule)

    def apply(row, inserting=False):
        require(doc.get("_id", row["_id"]) == row["_id"], "replacement cannot change identity")
        return {"_id": row["_id"], **deepcopy(doc)}

    return apply


def same_doc(left, right):
    return left.keys() == right.keys() and all(same_pattern(v, right[k]) for k, v in left.items())


def independent_key(selector):
    fields(selector, ["_id"])
    require(type(selector["_id"]) is int, "independent integer key")
    return selector["_id"]


def supplied_document(op):
    """Return the literal insert document, or None for the published parse failures."""
    require(type(op["u"]) is list and type(op.get("c", {})) is dict and not op.get("multi"),
            "single supplied pipeline update")
    doc = op.get("c", {}).get("new")
    if not op.get("upsert") or type(doc) is not dict:
        return None
    fields(op["q"], ["_id"])
    fields(op["c"], ["new"])
    require("_id" not in doc and all(type(v) in (bool, int) for v in doc.values()),
            "flat supplied document with query identifier")
    validate(doc, stored=True)
    return doc


def update(data, request, rules, reject=None, default=None):
    fields(request, ["update", "updates"], ["let", "ordered"])
    scope = variables(request, rules)
    operations = request["updates"]
    require(type(operations) is list and operations, "expected nonempty updates")
    ordered = request.get("ordered", True)
    if "ordered" in request:
        require(type(ordered) is bool and all(type(op) is dict and op.get("upsertSupplied") is True
                                             and "q" in op for op in operations), "supplied batch")
        require(ordered or len({independent_key(op["q"]) for op in operations}) == len(operations),
                "independent unordered upserts")
    rules.add("update.counts")
    n = modified = 0
    inserted = []
    errors = []
    for index, op in enumerate(operations):
        fields(op, ["q", "u"], ["upsert", "upsertSupplied", "multi", "sort", "arrayFilters", "c", "collation"])
        mode = collation.operation(op, default, rules)
        require(not mode or mode["locale"] == "simple"
                or type(op["u"]) is dict and set(op["u"]) == {"$set"}
                and ("arrayFilters" not in op or filtered.active(op["u"])),
                "collated assignment only")
        multi, upsert = op.get("multi", False), op.get("upsert", False)
        require(type(multi) is bool and type(upsert) is bool, "boolean update options")
        if (len(operations) == 1 and not upsert and set(op) <= {"q", "u", "multi", "upsert"}
                and filtered.unbound_assignment(op["u"])):
            fields(op["q"], [], ["_id"])
            require(op["q"] == {} and multi or type(op["q"].get("_id")) is int, "ordinary array assignment")
            rules.add("update.unbound_filter")
            errors.append(write_error(index, 2))
            break
        local = scope
        supplied = op.get("upsertSupplied", False)
        require(type(supplied) is bool, "boolean supplied upsert flag")
        if supplied:
            doc = supplied_document(op)
            if doc is None:
                rules.add("update.supplied_error")
                errors.append(write_error(index, 9))
                if index + 1 < len(operations):
                    rules.add("crud.stop" if ordered else "crud.continue")
                if ordered:
                    break
                continue
            rules.add("update.supplied")
        if "c" in op:
            require(type(op["u"]) is list and not scope, "per-update constants only")
            require(supplied or type(op["c"]) is dict and all(type(v) is int for v in op["c"].values()),
                    "int32 c constants")
            local = bindings(op["c"], None, rules, {})
            rules.add("write.variables")
        selected = choose(data, op["q"], op.get("sort"), multi, rules, scope, mode, upsert=upsert)
        if current_date.malformed(op["u"]):
            require(len(operations) == 1 and selected and set(op) == {"q", "u"}, "isolated invalid date")
            rules.add("date.reject")
            error = Contains({"index": Number(index, True), "code": Kind.INTEGER, "errmsg": Kind.NONEMPTY})
            return Contains({"ok": Number(1), "n": Number(0, True), "nModified": Number(0, True),
                             "writeErrors": [error]}, ("writeConcernError", "upserted"))
        if "sort" in op:
            require(type(op["sort"]) is dict, "invalid sort")
            rules.add("update.sorted")
        replacing = type(op["u"]) is dict and not any(k.startswith("$") for k in op["u"])
        if type(op["u"]) is list:
            require("arrayFilters" not in op, "array filters on pipeline update")
            apply = pipeline(op["u"], rules, local)
        elif replacing:
            require(not multi and "arrayFilters" not in op, "only single replacements")
            apply = replace(op["u"], rules)
        else:
            apply = modifications(op["u"], rules, op["q"], op.get("arrayFilters"), mode)
        if multi:
            rules.add("update.multi")
        if upsert and multi and selected and op["q"] == {}:
            # Every row matches. No need to predict a generated identifier.
            rules.add("update.upsert")
        elif upsert:
            if filtered.active(op["u"]):
                filtered.equality(op["q"])
                require(op["q"]["_id"] not in data or selected, "conflicting array upsert key")
            else:
                fields(op["q"], ["_id"], ["x"])
            if "x" in op["q"] and not filtered.active(op["u"]):
                require(type(op["q"]["x"]) is int and type(op["u"]) is dict and set(op["u"]) == {"$inc"},
                        "integer equality and increment upsert")
                require(op["q"]["_id"] not in data or selected, "conflicting upsert key")
            if op["q"]["_id"] is None:
                # Every stored row has an explicit key here. Null cannot select a missing field.
                change = op["u"]
                require(len(operations) == 1 and set(data) <= {None} and not scope and not mode
                        and op["q"] == {"_id": None} and set(op) <= {"q", "u", "upsert", "multi"}
                        and type(change) is dict and (set(change) == {"value"} or (
                            set(change) == {"$set"} and type(change["$set"]) is dict
                            and set(change["$set"]) == {"value"}))
                        and type(change.get("$set", change)["value"]) is int,
                        "isolated null identifier upsert")
                rules.add("update.null_id")
            else:
                require(type(op["q"]["_id"]) is int, "upsert requires int32 _id equality")
            if not supplied:
                rules.add("update.upsert")
        if not selected and upsert:
            row = {"_id": op["q"]["_id"], **doc} if supplied else apply(op["q"], inserting=True)
            require(not reject or not reject(row), "unmodeled upsert constraint failure")
            data[row["_id"]] = row
            n += 1
            inserted.append(Contains({"index": Number(index, True), "_id": row["_id"]}))
        for row in selected:
            try:
                new = apply(row)
            except filtered.Conflict:
                rules.add("modify.filter_conflict")
                code = 40
            except write_paths.PathNotViable:
                rules.add("path.invalid")
                code = 28
            else:
                violation = reject(new) if reject else None
                code = violation.code if violation else None
            if code is not None:
                require(len(operations) == 1 and not multi, "one rejected update at a time")
                return Contains({"ok": Number(1), "n": Number(0, True),
                                 "nModified": Number(0, True),
                                 "writeErrors": [write_error(index, code)]},
                                ("writeConcernError", "upserted"))
            data[row["_id"]] = new
            n += 1
            # A replacement can differ as supplied even if restoring the existing
            # identifier gives the same post-image. See null_upserts.controls.
            modified += not (same_pattern(row, op["u"]) if replacing else same_doc(row, new))
    result = {"ok": Number(1), "n": Number(n, True), "nModified": Number(modified, True)}
    if inserted:
        result["upserted"] = inserted if ordered else Bag(inserted)
    if errors:
        result["writeErrors"] = errors if ordered else Bag(errors)
    forbidden = ("writeErrors", "writeConcernError", "upserted")
    return Contains(result, tuple(name for name in forbidden if name not in result))


def delete(data, request, rules, default=None):
    fields(request, ["delete", "deletes"], ["let"])
    scope = variables(request, rules)
    operations = request["deletes"]
    require(type(operations) is list and operations, "expected nonempty deletes")
    n = 0
    for op in operations:
        fields(op, ["q", "limit"], ["collation"])
        mode = collation.operation(op, default, rules)
        limit = op["limit"]
        require(type(limit) is int and limit in (0, 1), "delete limit must be zero or one")
        rules.add("delete.one" if limit else "delete.many")
        selected = choose(data, op["q"], None, not limit, rules, scope, mode)
        for row in selected:
            del data[row["_id"]]
        n += len(selected)
    return ok(n=Number(n, True))


def find_and_modify(data, request, rules, reject=None, default=None, *, indexes=None):
    fields(request, ["findAndModify"],
           ["query", "sort", "update", "remove", "new", "upsert", "fields", "arrayFilters", "let", "collation"])
    scope = variables(request, rules)
    remove = request.get("remove", False)
    upsert = request.get("upsert", False)
    after = request.get("new", False)
    require(all(type(x) is bool for x in (remove, upsert, after)), "boolean modify options")
    require(remove != ("update" in request) and not (remove and (after or upsert)),
            "choose one compatible modification")
    selector = request.get("query", {})
    mode = collation.operation(request, default, rules)
    if "fields" in request and (reason := projection.violation(request["fields"])):
        rules.add(reason)
        return fail()
    if after and any(key.endswith(".$") for key in request.get("fields", {})):
        rules.add("atomic.position_after")
        return fail()
    if current_date.malformed(request.get("update")):
        rules.add("date.reject")
        return fail()
    # Explicit binary collation on an integer key selects exactly what the
    # default binary comparison selects for these modifier and replacement calls.
    binary_key = (mode == {"locale": "simple"} and set(selector) == {"_id"} and type(selector["_id"]) is int
                  and "arrayFilters" not in request)
    require(not mode or binary_key or remove or type(request["update"]) is dict and set(request["update"]) == {"$set"}
            and ("arrayFilters" not in request or filtered.active(request["update"])),
            "collated remove, assignment or binary key change only")
    score = None
    if fulltext.has_text(selector):
        require(not (upsert or mode or scope), "simple text image")
        selected, score = fulltext.modification(data, indexes, request, rules)
    else:
        selected = choose(data, selector, request.get("sort"), False, rules, scope, mode, upsert=upsert)
    before = selected[0] if selected else None
    value = before
    status = {"n": Number(len(selected), True)}
    if remove:
        rules.add("atomic.remove")
        if before is not None:
            del data[before["_id"]]
    else:
        rules.update(("atomic.change", "atomic.value"))
        if type(request["update"]) is list:
            require("arrayFilters" not in request, "array filters on pipeline update")
            apply = pipeline(request["update"], rules, scope)
        elif type(request["update"]) is dict and not any(k.startswith("$") for k in request["update"]):
            require("arrayFilters" not in request, "array filters on replacement")
            apply = replace(request["update"], rules, "atomic.replace")
        else:
            apply = modifications(request["update"], rules, selector, request.get("arrayFilters"), mode)
        status["updatedExisting"] = before is not None
        if upsert:
            if filtered.active(request["update"]):
                filtered.equality(selector)
                require(selector["_id"] not in data or before is not None, "conflicting array upsert key")
            else:
                fields(selector, ["_id"])
            require(type(selector["_id"]) is int, "explicit upsert identifier")
            rules.add("atomic.upsert")
        if before is not None or upsert:
            try:
                post = apply(before if before is not None else selector, inserting=before is None)
            except filtered.Conflict:
                rules.add("modify.filter_conflict")
                return Contains(fail(40).fields, ("writeErrors", "value"))
            except write_paths.PathNotViable:
                rules.add("path.invalid")
                return Contains(fail(28).fields, ("writeErrors",))
            if reject and (violation := reject(post)):
                if violation.code in (11000, 121):
                    rules.add("atomic.unique" if violation.code == 11000 else "atomic.validation")
                return Contains({**fail(violation.code).fields, **violation.info}, ("writeErrors",))
            data[post["_id"]] = post
            if before is None:
                status.update(n=Number(1, True), upserted=post["_id"])
            if after:
                value = post
    if score is not None and "fields" in request:
        value = {**value, "score": score}
    elif "fields" in request:
        projected = projection.apply([value] if value is not None else [], request["fields"], selector, rules,
                                     mode, scope=scope)
        value = projected[0] if projected else None
    return ok(value=value, lastErrorObject=Contains(status))
