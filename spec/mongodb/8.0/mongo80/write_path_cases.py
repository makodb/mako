"""Array offset writes, numeric fields, index ambiguity and post-error validation."""

from dataclasses import replace

from . import stable_client, write_paths
from .catalog_client import CatalogClient, index_name
from .client import ComparedCall
from .model import Model
from .terms import Number, SourceReview, require


def primary_conflicts():
    yield "first", [{"0": 2}], "a.0"
    yield "last", [2, {"0": 3}], "a.0"
    yield "other", [{"1": 1}, "c"], "a.1"


def ambiguous():
    yield from primary_conflicts()
    yield "partial", [[1], {"0": [1]}], "a.0.0"
    yield "subfield", [{"0": {"c": []}}], "a.0.c"
    yield "inner", [{"b": [{"0": 1}]}], "a.b.0"
    yield "coordinate", [[{"0": 1}]], "a.0.0"
    for depth in range(1, 7):
        yield "depth_" + str(depth), [{"0": [{"0": 1}]}], "a" + ".0" * depth


def controls():
    yield "word", [{"0": 1}], "a.b", None
    yield "negative", [{"-1": 1}], "a.-1", 1
    yield "zeros", [{"00": 1}], "a.00", 1
    yield "overflow", [{"1": 1}], "a.1", 1
    yield "nested", [[1]], "a.0.0", 1
    yield "selected", [[{"b": 1}]], "a.0.b", 1
    yield "named", {"0": {"c": 2}}, "a.0.c", 2


def changes():
    yield "extend", [{"b": 0}, {"b": 1}], "a.2.b"
    yield "padding", [{"b": 0}], "a.2.b"
    yield "empty", [], "a.2"
    yield "object", {"b": 0}, "a.2.b"
    yield "named", {"2": {"b": 1}}, "a.2.b"
    yield "nested", [[1]], "a.0.2"
    yield "inside", [{"b": 1}], "a.0.b"
    yield "slot", [1, 3], "a.0"


def nulls():
    yield "slot", [None], "a.0", "$unset"
    yield "nested", [[None]], "a.0.0", "$unset"
    yield "missing", [], "a.0", "$unset"
    yield "field", {"0": None}, "a.0", "$unset"
    yield "set", [None], "a.0", "$set"
    yield "object", {"0": None}, "a.0", "$set"


def mixed_nulls():
    """Same update for every row. Vary addressing and the number of null slots."""
    yield "first", "a.0", [[None], [1], [], {"0": None}, {"n": 1}, None]
    yield "second", "a.1", [[1, None], [2, None], [None], [], [0, 1, 2], {"1": 1}]
    yield "inside", "a.0.0", [[[None]], [[1]], [[]], [{"0": None}], {"0": [None]}, [None]]
    yield "member", "a.b.0", [{"b": [None]}, {"b": {"0": None}}, {"b": []}, {"c": [None]}]
    yield "only", "a.0", [[None], [None, None], [], {}]


def present(row, path):
    """The published unset example checks for a present address before assigning null."""
    current = row
    for name in path.split("."):
        if type(current) is dict and name in current:
            current = current[name]
        elif type(current) is list:
            i = write_paths.offset(name)
            if i is None or i >= len(current):
                return False
            current = current[i]
        else:
            return False
    return True


def compare_clear(step, total, *, driver):
    # Calculate this count independently of BSON equality. On both paths
    # keep the same match count, absent fields and state observations.
    if driver:
        expected = stable_client.annotate(step, None).expect
        reply = expected.fields["reply"]
        if reply.fields["modifiedCount"] == total:
            return step
        require(reply.fields["modifiedCount"] < total <= reply.fields["matchedCount"], "clear cardinality")
        other = replace(reply, fields={**reply.fields, "modifiedCount": total})
        call = replace(step, rules=(*step.rules, "client.null_clear"))
        return ComparedCall.alongside(call, "client.present_clear",
                                      replace(expected, fields={**expected.fields, "reply": other}))
    result = step.expect.fields
    changed = result["nModified"].value
    require(("path.already_null" in step.rules) == (changed < total <= result["n"].value)
            and changed <= total, "unchanged null array members")
    if changed == total:
        return step
    other = replace(step.expect, fields={**result, "nModified": Number(total, True)})
    return replace(step, review=SourceReview("path.present_clear", other))


def clear(target, path, value, *, many=False, driver=False):
    data = target.data if driver else target.state.data
    require(many or set(data) == {1}, "single clear needs a single selected document")
    total = sum(present(row, path) for row in data.values())
    selector = {} if many else {"_id": 1}
    op = {"$unset": {path: value}}
    if driver:
        target.update(selector, op, many=many)
        steps = target.calls
    else:
        statement = {"q": selector, "u": op}
        if many:
            statement["multi"] = True
        target.issue({"update": target.collection, "updates": [statement]})
        steps = target.steps
    steps[-1] = compare_clear(steps[-1], total, driver=driver)


def mixed(*, driver):
    for suffix, path, items in mixed_nulls():
        name = "write_path_null_many_" + suffix
        docs = [{"_id": i, "a": value} for i, value in enumerate(items, 1)]
        if driver:
            plan = CatalogClient(name)
            plan.insert(docs, many=True)
            plan.catalog.exists = True
            clear(plan, path, 1, many=True, driver=True)
            plan.find({}, sort={"_id": 1})
        else:
            plan = Model(name, "items", "catalog_path_null_many_" + suffix)
            plan.issue({"insert": plan.collection, "documents": docs})
            clear(plan, path, 1, many=True)
            read(plan)
        yield plan.finish()


def seed(name, item):
    m = Model("write_path_" + name, "items", "catalog_path_" + name)
    m.issue({"insert": m.collection, "documents": [{"_id": 1, "a": item}]})
    return m


def build(m, path):
    m.issue({"createIndexes": m.collection, "indexes": [{"key": {path: 1}, "name": "numeric"}]})


def read(m):
    m.issue({"find": m.collection, "sort": {"_id": 1}})


def verify(m):
    m.issue({"listIndexes": m.collection})
    m.issue({"validate": m.collection, "full": True})
    read(m)


def change(m, name, path):
    m.issue({"update": m.collection, "updates": [{"q": {"_id": 1}, "u": {name: {path: 2}}}]})


def conflict_update(m, path):
    change(m, "$set", path)
    verify(m)
    m.issue({"findAndModify": m.collection, "query": {"_id": 1}, "new": True, "update": {"$set": {path: 2}}})
    verify(m)


def histories():
    yield from mixed(driver=False)
    for name, item, path, op in nulls():
        m = seed("null_" + name, item)
        if op == "$unset":
            clear(m, path, 1)
        else:
            m.issue({"update": m.collection, "updates": [{"q": {"_id": 1}, "u": {op: {path: None}}}]})
        read(m)
        yield m.finish()
    for name, item, path in ambiguous():
        m = seed("index_" + name, item)
        build(m, path)
        verify(m)
        yield m.finish()
    for name, item, path, target in controls():
        m = seed("control_" + name, item)
        build(m, path)
        verify(m)
        if target is not None:
            for hint in ({"$natural": 1}, "numeric"):
                m.issue({"find": m.collection, "filter": {path: target}, "hint": hint})
        yield m.finish()
    for name, item, path in changes():
        m = seed("address_" + name, item)
        for operation in ("$set", "$set", "$unset", "$unset"):
            if operation == "$unset":
                clear(m, path, 2)
            else:
                change(m, operation, path)
            read(m)
        yield m.finish()
    for name, item, path in (("scalar", 1, "a.b"), ("array", [{"b": 1}], "a.b"),
                              ("null", [None], "a.0.b"), ("inner", [{"b": 1}], "a.0.b.x")):
        m = seed("invalid_" + name, item)
        conflict_update(m, path)
        change(m, "$unset", path)
        read(m)
        yield m.finish()
    m = seed("indexed_update", [{}])
    build(m, "a.0.c")
    for path in ("a.0.0", "a.0.0.b"):
        conflict_update(m, path)
    change(m, "$set", "a.1.b.0.0")
    verify(m)
    yield m.finish()
    for name, item, path in primary_conflicts():
        m = seed("insert_" + name, [])
        build(m, path)
        m.issue({"insert": m.collection,
                 "documents": [{"_id": 2, "a": [1]}, {"_id": 3, "a": item}, {"_id": 4, "a": [4]}]})
        verify(m)
        m.issue({"insert": m.collection, "documents": [{"_id": 3, "a": [3]}]})
        verify(m)
        yield m.finish()


def setup(name, item):
    c = CatalogClient("write_path_" + name)
    c.insert([{"_id": 1, "a": item}])
    c.catalog.exists = True
    return c


def clients():
    yield from mixed(driver=True)
    for name, item, path, op in nulls():
        c = setup("null_" + name, item)
        if op == "$unset":
            clear(c, path, 1, driver=True)
        else:
            c.update({"_id": 1}, {op: {path: None}})
        c.find({}, sort={"_id": 1})
        yield c.finish()
    for name, item, path in primary_conflicts():
        c = setup("index_" + name, item)
        c.create([{"keys": {path: 1}, "options": {"name": "numeric"}}])
        c.indexes()
        c.find({}, sort={"_id": 1})
        yield c.finish()
        c = setup("insert_" + name, [])
        keys = {path: 1}
        c.record("collection_keys_to_index_string", "client.index_name",
                 args={"keys": keys}, name=index_name(keys))
        c.create([{"keys": keys, "options": {}}])
        c.insert([{"_id": 2, "a": item}])
        c.insert([{"_id": 3, "a": [3]}, {"_id": 4, "a": item}, {"_id": 5, "a": [5]}], many=True)
        c.indexes()
        c.find({}, sort={"_id": 1})
        yield c.finish()
    for name, item, path in changes():
        c = setup("address_" + name, item)
        for operation in ("$set", "$set", "$unset", "$unset"):
            if operation == "$unset":
                clear(c, path, 2, driver=True)
            else:
                c.update({"_id": 1}, {operation: {path: 2}})
            c.find({}, sort={"_id": 1})
        yield c.finish()
