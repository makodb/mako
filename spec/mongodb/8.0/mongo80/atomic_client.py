"""Public libmongoc find-and-modify options, return images and server errors."""

from .client import Client
from .query import fields
from .terms import Contains, Kind, require
from .writes import find_and_modify


class AtomicClient(Client):
    def setup(self, command):
        require(next(iter(command)) in ("createIndexes", "collMod"), "catalog setup only")
        self.catalog.exists |= bool(self.data)
        reply = self.catalog.transition(command, "contract", self.collection, self.data, set())
        require("code" not in reply.fields, "successful setup required")
        self.call("write_command_with_opts", {"command": command}, ("client.write_command",),
                  [command], reply=reply)

    def modify(self, method, options, *, bypass=False):
        names = {"findOneAndUpdate": "update", "findOneAndReplace": "replacement",
                 "findOneAndDelete": None}
        field = names[method]
        fields(options, ["filter", *([field] if field else [])],
               ["sort", "projection", "returnDocument", "upsert", "let", "comment", "hint", "collation",
                "arrayFilters"])
        args = {"filter": options["filter"]}
        cmd = {"findAndModify": self.collection, "query": options["filter"]}
        rules = ["client.atomic"]
        if field is None:
            args["remove"] = cmd["remove"] = True
        else:
            args["update"] = cmd["update"] = options[field]
        if "sort" in options:
            args["sort"] = cmd["sort"] = options["sort"]
        if "projection" in options:
            args["fields"] = cmd["fields"] = options["projection"]
        if options.get("upsert"):
            args["upsert"] = cmd["upsert"] = True
        image = options.get("returnDocument", "Before")
        require(image in ("Before", "After"), "unknown result image")
        if image == "After":
            args["new"] = cmd["new"] = True
        extra = {k: options[k] for k in ("let", "comment", "hint", "collation", "arrayFilters") if k in options}
        if "arrayFilters" in extra:
            require(field == "update" and type(cmd["update"]) is dict
                    and type(extra["arrayFilters"]) is list and extra["arrayFilters"], "modifier array filters")
            rules.append("client.atomic_filters")
        if "collation" in extra:
            rules.append("client.collated_atomic")
        if "hint" in extra:
            require(extra["hint"] in ("_id_", {"_id": 1}), "primary hint only")
            rules.append("client.atomic_hint")
        if extra:
            if extra.keys() - {"arrayFilters"}:
                rules.append("client.atomic_options")
            args["opts"] = extra
        reject = self.catalog.constraint(self.data, set(), bypass)
        modeled = {k: v for k, v in extra.items() if k in ("let", "collation", "arrayFilters")}
        reply = find_and_modify(self.data, {**cmd, **modeled}, set(), reject,
                                default=self.catalog.default_collation, indexes=self.catalog.indexes)
        error = {}
        if "code" in reply.fields:
            rules.append("client.atomic_error")
            error["error"] = Contains({"domain": "server", "code": reply.fields["code"],
                                       "message": Kind.NONEMPTY})
        absent = ("collation",) if self.catalog.default_collation and "collation" not in extra else ()
        self.call("find_and_modify_with_opts", args, tuple(rules), [{**cmd, **extra}],
                  success=not error, absent=absent, reply=reply, **error)
        return self.calls[-1]


def histories():
    c = AtomicClient("images")
    c.insert([{"_id": 1, "x": 1}, {"_id": 2, "x": 2}], many=True)
    c.modify("findOneAndUpdate", {"filter": {}, "sort": {"_id": -1}, "update": {"$inc": {"x": 3}},
                                  "projection": {"x": 1, "_id": 0}, "comment": "image"})
    c.modify("findOneAndUpdate", {"filter": {"$expr": {"$eq": ["$_id", "$$id"]}},
                                  "let": {"id": 1, "copy": "hello"},
                                  "update": [{"$set": {"x": "$$copy"}}], "returnDocument": "After"})
    c.modify("findOneAndReplace", {"filter": {"_id": 1}, "replacement": {"v": 1}, "hint": "_id_"})
    c.modify("findOneAndDelete", {"filter": {"_id": 2}, "hint": {"_id": 1},
                                  "comment": {"step": "remove"}})
    c.modify("findOneAndDelete", {"filter": {"_id": 2}})
    c.modify("findOneAndUpdate", {"filter": {"_id": 5}, "upsert": True,
                                  "update": {"$inc": {"x": 6}}, "returnDocument": "After"})
    c.find({}, sort={"_id": 1})
    yield c.finish()

    for unique in (True, False):
        c = AtomicClient("duplicate" if unique else "reject")
        c.insert([{"_id": 1, "x": "shared"}])
        if unique:
            c.setup({"createIndexes": c.collection, "indexes": [
                {"key": {"x": 1}, "name": "x_1", "unique": True}]})
            c.modify("findOneAndUpdate", {"filter": {"_id": 2}, "upsert": True,
                                          "update": {"$set": {"x": "shared"}}})
        else:
            c.setup({"collMod": c.collection, "validator": {"x": {"$type": "string"}}})
            c.modify("findOneAndUpdate", {"filter": {"_id": 1}, "update": {"$set": {"x": 5}}})
        c.find({}, sort={"_id": 1})
        yield c.finish()
