"""Collection, index and validation transitions in a private database."""

from copy import deepcopy
from dataclasses import dataclass, field

from . import collation, fulltext, geo, index_conditions, write_paths
from .predicate import predicate
from .query import fields, simple
from .terms import Bag, Bind, Contains, Kind, Long, Number, Ref, fail, ok, require


COMMANDS = {"create", "listCollections", "drop", "renameCollection", "collMod",
            "listIndexes", "createIndexes", "dropIndexes", "validate",
            "listDatabases", "dropDatabase"}
ADMIN = {"renameCollection", "listDatabases"}
COMMENT = {"listCollections", "listDatabases", "listIndexes", "createIndexes", "dropIndexes",
           "drop", "dropDatabase", "killCursors", "collMod"}


def primary():
    return {"_id_": {"name": "_id_", "key": {"_id": 1}}}


def remove_indexes(indexes, selector, rules):
    """Plan the whole selection against an unchanged ready catalog."""
    if type(selector) is str and selector == "*":
        rules.add("catalog.drop_index")
        return primary(), ok()
    if type(selector) is dict:
        require(len(selector) == 1 and all(type(v) is int and v in (-1, 1) for v in selector.values()),
                "one ordinary key direction")
        names = [name for name, spec in indexes.items() if spec["key"] == selector]
        require(len(names) == 1, "one index for the selected key pattern")
        rule = "catalog.drop_key"
    elif type(selector) is list:
        require(selector and all(Kind.NONEMPTY.accepts(name) for name in selector)
                and len(set(selector)) == len(selector), "distinct index names")
        names = selector
        rule = "catalog.drop_array"
    else:
        require(type(selector) is str and selector in indexes, "known index name")
        names = [selector]
        rule = "catalog.drop_index"
    if "_id_" in names or any(name not in indexes for name in names):
        rules.add("catalog.drop_star_array" if "*" in names else "catalog.drop_denied")
        return indexes, fail() if "_id_" in names else fail(27)
    rules.add(rule)
    return {name: spec for name, spec in indexes.items() if name not in names}, ok()


@dataclass
class Rejection:
    code: int
    info: dict


@dataclass
class Catalog:
    exists: bool = False
    indexes: dict = field(default_factory=primary)
    validator: dict | None = None
    level: str = "strict"
    action: str = "error"
    images: bool = False
    generation: int = 0
    identity: Ref | None = None
    default_collation: dict | None = None

    def capture(self, cmd, rules):
        fields(cmd, [next(iter(cmd)), "changeStreamPreAndPostImages"])
        options = cmd["changeStreamPreAndPostImages"]
        fields(options, ["enabled"])
        require(type(options["enabled"]) is bool, "boolean image setting")
        self.images = options["enabled"]
        rules.add("catalog.images")

    def configure(self, request, rules):
        level = request.get("validationLevel", self.level)
        require(level in ("strict", "moderate"), "strict or moderate validation")
        action = request.get("validationAction", self.action)
        require(action in ("warn", "error"), "unsupported validation action")
        if "validator" in request:
            # Parse the complete predicate even on a new collection.
            predicate(request["validator"], rules if "$jsonSchema" in request["validator"] else set())
            self.validator = deepcopy(request["validator"])
        self.level = level
        self.action = action
        rules.add("validation.configure")

    def constraint(self, data, rules, bypass):
        if bypass:
            rules.add("validation.bypass")
        test = predicate(self.validator, set()) if self.validator is not None else None

        def reject(row):
            enforce = test is not None and not bypass
            if enforce and self.level == "moderate":
                rules.add("validation.moderate")
                before = data.get(row["_id"])
                enforce = before is None or test(before)
            if enforce and not test(row):
                if self.action == "error":
                    rules.add("validation.reject")
                    return Rejection(121, {"errInfo": Contains({"failingDocumentId": row["_id"],
                                                                "details": Kind.DOCUMENT})})
                rules.add("validation.warn")
            for name, spec in self.indexes.items():
                if any(write_paths.ambiguous(row, key) for key in spec["key"] if "." in key):
                    rules.add("path.ambiguous_write")
                    return Rejection(16746, {})
                if "expireAfterSeconds" in spec:
                    index_conditions.retained(row, next(iter(spec["key"])))
                if name == "_id_" or not (spec.get("unique") or spec.get("prepareUnique")):
                    continue
                key, = spec["key"]
                if spec.get("prepareUnique"):
                    rules.add("convert_index.new")
                    before = data.get(row["_id"])
                    if before and before.get(key) == row.get(key):
                        continue
                included = index_conditions.membership(spec)
                if "partialFilterExpression" in spec:
                    rules.add("partial.unique")
                elif spec.get("sparse") or key not in row:
                    rules.add("catalog.sparse")
                if not included(row):
                    continue
                require(type(row.get(key)) not in (dict, list), "single scalar index key")
                for current in data.values():
                    if current["_id"] == row["_id"] or not included(current):
                        continue
                    mode = spec.get("collation", self.default_collation)
                    if collation.equivalent(current.get(key), row.get(key), mode):
                        if spec.get("unique"):
                            rules.add("catalog.unique")
                        if mode:
                            rules.add("collation.unique")
                        return Rejection(11000, {"keyPattern": spec["key"],
                                                 "keyValue": {key: row.get(key)}})
            return None

        return reject

    def create_indexes(self, definitions, data, rules):
        require(type(definitions) is list and definitions, "expected named indexes")
        rules.add("catalog.build")
        before = len(self.indexes)
        for definition in definitions:
            fields(definition, ["name", "key"], ["unique", "hidden", "sparse", "collation",
                                                  "partialFilterExpression", "expireAfterSeconds",
                                                  *fulltext.INDEX_OPTIONS, *geo.PLANAR, *geo.SPHERICAL])
            if "partialFilterExpression" in definition or "expireAfterSeconds" in definition:
                require(len(definitions) == 1 and not self.default_collation and "collation" not in definition,
                        "one filtered or expiring index with simple collation")
            mode = definition.get("collation", self.default_collation)
            if "collation" in definition or mode:
                collation.validate(mode)
                rules.add("collation.index")
            name = definition["name"]
            require(type(name) is str, "index name")
            for part in name.split("."):
                simple(part)
            key = definition["key"]
            require(type(key) is dict and len(key) == 1, "one key per index")
            path, direction = next(iter(key.items()))
            if type(path) is str and "." in path:
                require(set(definition) == {"name", "key"} and not mode and type(direction) is int,
                        "ordinary non-unique dotted index")
                for part in path.split("."):
                    simple(part)
                rules.add("paths.index")
                if any(part.lstrip("-").isdecimal() for part in path.split(".")[1:]):
                    rules.add("path.index_position")
                if any(write_paths.ambiguous(row, path) for row in data.values()):
                    require(len(definitions) == 1 and name not in self.indexes, "one new index")
                    rules.add("path.ambiguous_build")
                    return fail(16746)
            else:
                simple(path)
            if direction in ("2d", "2dsphere"):
                require(len(definitions) == 1 and not mode, "one simple geospatial index")
                if error := geo.definition(definition, data.values(), rules):
                    return error
            elif direction == "text":
                fulltext.definition(definition, rules)
                if any(other != name and "text" in idx["key"].values() for other, idx in self.indexes.items()):
                    require(len(definitions) == 1, "one additional text index")
                    rules.add("fulltext.single")
                    return fail()
                if set(definition) == {"name", "key"}:
                    rules.add("catalog.text")
            else:
                require(not (fulltext.INDEX_OPTIONS | geo.PLANAR | geo.SPHERICAL).intersection(definition),
                        "special options require a corresponding index")
                require(type(direction) is int and direction in (1, -1), "ordinary index direction")
            for option in ("unique", "hidden", "sparse"):
                require(option not in definition or definition[option] is True,
                        "only enabled options in this profile")
            if error := index_conditions.validate(self.indexes, definition, data, rules):
                return error
            if definition.get("hidden"):
                rules.add("catalog.build_hidden")
            if name in self.indexes:
                require(self.indexes[name] == definition, "conflicting definitions")
            else:
                require(all(index["key"] != key for index in self.indexes.values()),
                        "equivalent key specification")
                if data and definition.get("unique"):
                    rules.add("catalog.unique_build")
                    seen = []
                    included = index_conditions.membership(definition)
                    for row in data.values():
                        if not included(row):
                            continue
                        value = row.get(path)
                        require(type(value) not in (dict, list), "single scalar index key")
                        if any(collation.equivalent(value, known, mode) for known in seen):
                            require(len(definitions) == 1, "one conflicting build at a time")
                            if mode:
                                rules.add("collation.unique")
                            return fail(11000)
                        seen.append(value)
                self.indexes[name] = deepcopy(definition)
        return ok(numIndexesBefore=Number(before, True), numIndexesAfter=Number(len(self.indexes), True))

    def transition(self, cmd, db, coll, data, rules):
        name = next(iter(cmd))
        arg = cmd[name]
        ns = db + "." + coll
        if name in ("listDatabases", "listCollections"):
            option = "authorized" + name[4:]
            if option in cmd:
                require(type(cmd[option]) is bool, "boolean authorization flag")
                cmd = {k: v for k, v in cmd.items() if k != option}
                rules.add("catalog.visibility")
        if name == "listDatabases":
            fields(cmd, [name, "filter", "nameOnly"])
            require(arg == 1 and cmd["filter"] == {"name": db} and cmd["nameOnly"] is True,
                    "exact database name filter")
            rules.add("catalog.databases")
            return ok(databases=[{"name": db}] if self.exists else [])
        if name == "listCollections":
            fields(cmd, [name, "filter", "nameOnly"])
            fields(cmd["filter"], ["name"])
            require(arg == 1 and type(cmd["nameOnly"]) is bool, "filtered collection listing")
            visible = self.exists and cmd["filter"]["name"] == coll
            rows = [{"name": coll, "type": "collection"}] if visible else []
            if not cmd["nameOnly"]:
                require(visible, "describe a known collection")
                rules.add("catalog.identity")
                uid = self.identity
                if uid is None:
                    self.identity = Ref(f"collection_{db}_{coll}_{self.generation}")
                    uid = Bind(self.identity.name, Kind.UUID, fresh=True)
                opts = Kind.DOCUMENT
                if self.default_collation:
                    opts = Contains({"collation": Contains(self.default_collation)})
                    rules.add("collation.metadata")
                if self.images:
                    opts = Contains({"changeStreamPreAndPostImages": {"enabled": True}})
                    rules.add("catalog.image_options")
                info = Contains({"uuid": uid, "readOnly": False})
                rows = [Contains({**rows[0], "options": opts, "info": info,
                                  "idIndex": Contains(primary()["_id_"])})]
            rules.add("catalog.collections")
            return ok(cursor=Contains({"id": Long(0), "ns": Kind.NONEMPTY, "firstBatch": rows}))
        if name == "create":
            fields(cmd, [name], ["validator", "validationLevel", "validationAction",
                                  "changeStreamPreAndPostImages", "collation"])
            require(arg == coll, "wrong name")
            if self.exists:
                require(len(cmd) == 1 and self.validator is None and not self.images and not self.default_collation,
                        "repeat identical create only")
            self.exists = True
            rules.add("catalog.create")
            if "collation" in cmd:
                require(len(cmd) == 2, "isolated collation option")
                self.default_collation = deepcopy(collation.validate(cmd["collation"]))
                require("strength" in self.default_collation, "word comparison collection default")
                rules.add("collation.collection")
            elif "changeStreamPreAndPostImages" in cmd:
                self.capture(cmd, rules)
            elif len(cmd) > 1:
                self.configure(cmd, rules)
            return ok()
        require(self.exists, "operation requires an existing collection")
        if name == "renameCollection":
            fields(cmd, [name, "to"], ["dropTarget"])
            require(arg == ns and cmd["to"].startswith(db + ".") and cmd["to"] != ns
                    and cmd.get("dropTarget", False) is False, "same database, unused target only")
            simple(cmd["to"].split(".", 1)[1])
            rules.add("catalog.rename")
            return ok()
        if name in ("drop", "dropDatabase"):
            fields(cmd, [name])
            require(arg == (coll if name == "drop" else 1), "unexpected drop argument")
            data.clear()
            self.exists = False
            self.indexes = primary()
            self.validator = None
            self.level = "strict"
            self.action = "error"
            self.images = False
            self.default_collation = None
            self.identity = None
            self.generation += 1
            rules.add("catalog.drop" if name == "drop" else "catalog.drop_database")
            return ok()
        require(arg == coll, "wrong collection")
        if name == "createIndexes":
            fields(cmd, [name, "indexes"])
            return self.create_indexes(cmd["indexes"], data, rules)
        if name == "listIndexes":
            fields(cmd, [name], ["cursor"])
            require(cmd.get("cursor", {}) == {}, "one batch only")
            rows = []
            for index in self.indexes.values():
                if "text" in index["key"].values():
                    # The internal key encoding of text indexes is outside this contract.
                    rules.add("catalog.text_list")
                    rows.append(Contains({"name": index["name"], "key": Kind.DOCUMENT}, ("ns",)))
                else:
                    spec = deepcopy(index)
                    if (geo.SPHERICAL | geo.PLANAR).intersection(spec):
                        rules.add("geo.options")
                        for key in (geo.SPHERICAL | geo.PLANAR).intersection(spec):
                            spec[key] = Number(spec[key], key not in ("min", "max"))
                    if "expireAfterSeconds" in spec:
                        spec["expireAfterSeconds"] = Number(spec["expireAfterSeconds"])
                    mode = spec.pop("collation", self.default_collation)
                    if mode and mode["locale"] != "simple":
                        spec["collation"] = Contains(mode)
                        rules.add("collation.metadata")
                    tracked = ("hidden", "expireAfterSeconds", "partialFilterExpression")
                    absent = ("ns",) + tuple(option for option in tracked if option not in index)
                    rows.append(Contains(spec, absent))
            rules.add("catalog.indexes")
            return ok(cursor=Contains({"id": Long(0), "ns": ns, "firstBatch": Bag(rows)}))
        if name == "dropIndexes":
            fields(cmd, [name, "index"])
            self.indexes, result = remove_indexes(self.indexes, cmd["index"], rules)
            return result
        if name == "collMod":
            if type(cmd.get("index")) is dict and {"prepareUnique", "unique"}.intersection(cmd["index"]):
                return index_conditions.convert(self.indexes, data, cmd, rules)
            if "changeStreamPreAndPostImages" in cmd:
                self.capture(cmd, rules)
                return ok()
            if "index" not in cmd:
                fields(cmd, [name], ["validator", "validationAction", "validationLevel"])
                require(len(cmd) > 1, "expected validation options")
                self.configure(cmd, rules)
                return ok()
            fields(cmd, [name, "index"])
            if "expireAfterSeconds" in cmd["index"]:
                return index_conditions.change(self.indexes, data, cmd["index"], rules)
            fields(cmd["index"], ["name", "hidden"])
            index, hidden = cmd["index"]["name"], cmd["index"]["hidden"]
            require(index in self.indexes and index != "_id_" and type(hidden) is bool,
                    "visibility change on a secondary index")
            rules.add("catalog.hidden")
            definition = self.indexes[index]
            old = definition.pop("hidden", False)
            if hidden:
                definition["hidden"] = True
            if old == hidden:
                return Contains({"ok": Number(1)}, ("hidden_old", "hidden_new"))
            return ok(hidden_old=old, hidden_new=hidden)
        if name == "validate":
            fields(cmd, [name], ["full"])
            require(type(cmd.get("full", False)) is bool, "boolean full validation")
            if cmd.get("full"):
                rules.add("path.validate")
            rules.add("catalog.validate")
            return ok(valid=True, nrecords=Number(len(data), True), nIndexes=Number(len(self.indexes), True))
        require(False, f"unsupported catalog command {name}")
