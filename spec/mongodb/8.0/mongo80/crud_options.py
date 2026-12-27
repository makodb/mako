"""Shared command options and statement-local failures for finite CRUD histories."""

from . import reads, writes
from .query import fields, literal, nat, simple
from .terms import Bag, Contains, Kind, Number, require


def installed(catalog, hint):
    require(catalog.exists, "a collection with known index definitions")
    if type(hint) is dict:
        require(len(hint) == 1 and type(next(iter(hint.values()))) is int
                and next(iter(hint.values())) == 1, "one ascending ordinary key")
        simple(next(iter(hint)))
    else:
        simple(hint)
    key = reads.hinted_keys(catalog.indexes, hint)
    if key is None:
        require(hint == "absent_index" and hint not in catalog.indexes, "unknown hint")
        return False
    spec, = [d for d in catalog.indexes.values() if hint in (d["name"], d["key"])]
    require(not (set(spec) - {"key", "name", "unique"}), "complete ordinary index")
    return True


def envelope(request, catalog, rules):
    name = next(iter(request))
    if name not in ("insert", "update", "delete", "findAndModify", "count", "distinct"):
        return
    if "maxTimeMS" in request:
        require(nat(request.pop("maxTimeMS")) == 0, "explicit unbounded operation")
        rules.add("crud.unbounded")
    if "comment" in request and name != "findAndModify":
        writes.validate(request.pop("comment"))
        rules.add("crud.comment")
    if name in ("count", "distinct") and "hint" in request:
        require(installed(catalog, request.pop("hint")), "existing read index")
        rules.add("crud.read_hint")


def statements(data, request, catalog, rules):
    """Project a batch of independent statements onto its executed successes."""
    name = next(iter(request))
    key = name + "s"
    ops = request.get(key)
    if name == "update" and type(ops) is list and ops and all(
            type(op) is dict and op.get("upsertSupplied") is True for op in ops):
        return None  # The pipeline update model tracks upserted indexes across errors.
    if "ordered" not in request and not (type(ops) is list and any(
            type(op) is dict and "hint" in op for op in ops)):
        return None
    fields(request, [name, key], ["ordered"])
    require(type(ops) is list and ops, "nonempty statement array")
    ordered = request.get("ordered", True)
    require(type(ordered) is bool, "boolean ordered")
    require(catalog.exists and catalog.default_collation is None and catalog.validator is None,
            "plain collection without validation failures")
    valid, errors = [], []
    selected = set()
    field = None
    stopped = False
    for i, op in enumerate(ops):
        fields(op, ["q", "u" if name == "update" else "limit"], ["hint"])
        q = op["q"]
        require(type(q) is dict and len(q) == 1, "single-field equality")
        attr, value = next(iter(q.items()))
        require(type(value) is int and value not in selected and field in (None, attr),
                "independent integer selections")
        literal(value)
        selected.add(value)
        field = simple(attr)
        require(all(type(row.get(field)) is int for row in data.values()),
                "present scalar selection field")
        require((name == "delete" and op["limit"] == 0)
                or sum(row[field] == value for row in data.values()) <= 1, "unambiguous matches")
        if name == "update":
            fields(op["u"], ["$set"])
            change = op["u"]["$set"]
            require(type(change) is dict and change and field not in change and "_id" not in change,
                    "selection-preserving assignment")
            require(all(not spec.get("unique") or change.keys().isdisjoint(spec["key"])
                        for spec in catalog.indexes.values()), "no other constraint failures")
            writes.validate(change)
        else:
            require(type(op["limit"]) is int and op["limit"] in (0, 1), "delete limit")
        usable = "hint" not in op or installed(catalog, op["hint"])
        if stopped:
            continue
        if not usable:
            rules.add("crud.bad_hint")
            errors.append(Contains({"index": Number(i, True), "code": Kind.INTEGER,
                                    "errmsg": Kind.NONEMPTY}))
            if i + 1 < len(ops):
                rules.add("crud.stop" if ordered else "crud.continue")
            stopped = ordered
        else:
            if "hint" in op:
                rules.add("crud.write_hint")
            valid.append({k: v for k, v in op.items() if k != "hint"})
    if valid:
        command = {name: request[name], key: valid}
        result = (writes.update if name == "update" else writes.delete)(data, command, rules)
        if not errors:
            return result
        counts = result.fields
    else:
        counts = {"ok": Number(1), "n": Number(0, True)}
        if name == "update":
            counts["nModified"] = Number(0, True)
    return Contains({**counts, "writeErrors": Bag(errors)}, ("writeConcernError", "upserted"))
