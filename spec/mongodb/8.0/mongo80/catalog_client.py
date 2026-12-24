"""Catalog enumeration and index model calls through libmongoc 2.6.1."""

from .client import Call, Client, event
from .query import fields, simple
from .terms import Contains, Kind, Long, OneOf, require


def drop_for_setup(target, rule):
    """Retain the raw outcome even when the runner accepts NamespaceNotFound."""
    native = OneOf((Contains({"success": True}, ("error",)),
                    Contains({"success": False, "error": Contains({"code": 26, "domain": "server",
                                                                   "message": Kind.NONEMPTY})})))
    request = {"api": "mongoc_collection_drop_with_opts", "collection": target, "observeCleanup": True}
    result = Contains({"native": native, "events": [event({"drop": target})]}, ("success", "error"))
    return Call((rule, "client.monitor"), "drop", request, result)


def index_name(keys):
    require(type(keys) is dict and keys, "nonempty ordinary index")
    require(all(type(d) in (int, Long) and d in (1, -1) for d in keys.values()),
            "directional keys only")
    for field in keys:
        require(type(field) is str, "index field name")
        for part in field.split("."):
            simple(part)
    return "_".join(f"{field}_{direction}" for field, direction in keys.items())


class CatalogClient(Client):
    def record(self, api, rule, command=None, *, args=None, **result):
        events = []
        name = None
        rules = [rule]
        if command:
            name = next(iter(command))
            db = "admin" if name == "listDatabases" else "contract"
            events.append({"name": name, "database": db, "command": Contains(command)})
            rules.append("client.monitor")
        request = {"api": "mongoc_" + api, "collection": self.collection, **(args or {})}
        expected = Contains({"success": True, "events": events, **result}, ("error",))
        self.calls.append(Call(tuple(rules), name, request, expected))

    def create(self, models):
        require(type(models) is list and models and self.catalog.exists, "index models on existing collection")
        specs = []
        for model in models:
            fields(model, ["keys"], ["options"])
            keys = model["keys"]
            options = model.get("options", {})
            fields(options, [], ["name", "hidden", "unique", "partialFilterExpression", "expireAfterSeconds"])
            require(len(keys) == 1, "single key index")
            specs.append({"key": keys, "name": index_name(keys), **options})
        opts = {"comment": "build"}
        cmd = {"createIndexes": self.collection, "indexes": specs}
        result = self.catalog.transition(cmd, "contract", self.collection, self.data, set())
        if getattr(result.fields.get("code"), "value", None) == 16746:
            self.call("create_indexes_with_opts", {"models": models, "opts": opts},
                      ("client.index_create", "client.index_ambiguous"), [{**cmd, **opts}],
                      success=False, reply=result,
                      error=Contains({"domain": "server", "code": 16746, "message": Kind.NONEMPTY}))
            return
        require("numIndexesAfter" in result.fields, "successful builds")
        self.record("collection_create_indexes_with_opts", "client.index_create", {**cmd, **opts},
                    args={"models": models, "opts": opts}, reply=result)

    def indexes(self):
        opts = {"comment": "list"}
        cmd = {"listIndexes": self.collection, "cursor": {}}
        if self.catalog.exists:
            result = self.catalog.transition(cmd, "contract", self.collection, self.data, set())
            rows = result.fields["cursor"].fields["firstBatch"]
            rule = "client.index_list"
        else:
            rows, rule = [], "client.index_absent"
        self.record("collection_find_indexes_with_opts", rule, {**cmd, **opts},
                    args={"opts": opts}, rows=rows)

    def remove(self, index=None):
        if index:
            cmd = {"dropIndexes": self.collection, "index": index}
            api, args = "collection_drop_index_with_opts", {"index": index}
        else:
            cmd = {"drop": self.collection}
            api, args = "collection_drop_with_opts", {}
        self.catalog.transition(cmd, "contract", self.collection, self.data, set())
        opts = {"comment": "cleanup"}
        self.record(api, "client.index_drop", {**cmd, **opts}, args={**args, "opts": opts})

    def collections(self):
        query = {"filter": {"name": self.collection}}
        self.record("database_has_collection", "client.collection_exists",
                    {"listCollections": 1, **query}, exists=self.catalog.exists,
                    errorCode=0, errorDomain=0, errorMessage="")
        opts = {**query, "comment": {"op": "lookup"}}
        cmd = {"listCollections": 1, **query, "nameOnly": True}
        listing = self.catalog.transition(cmd, "contract", self.collection, self.data, set())
        rows = listing.fields["cursor"].fields["firstBatch"]
        self.record("database_find_collections_with_opts", "client.collection_list",
                    {**cmd, **opts}, args={"opts": {**opts, "nameOnly": True}}, rows=rows)
        self.record("database_get_collection_names_with_opts", "client.collection_names",
                    {**cmd, **opts}, args={"opts": opts}, names=[r["name"] for r in rows])

    def databases(self, name):
        require(self.catalog.exists and name in ("contract", "catalog_c_not_created"),
                "one known database and a reserved absent name")
        opts = {"filter": {"name": name}, "comment": "lookup"}
        cmd = {"listDatabases": 1, "nameOnly": True, **opts}
        rows = [{"name": name}] if name == "contract" else []
        self.record("client_find_databases_with_opts", "client.database_list", cmd,
                    args={"opts": {**opts, "nameOnly": True}}, rows=rows)
        self.record("client_get_database_names_with_opts", "client.database_names", cmd,
                    args={"opts": opts}, names=[r["name"] for r in rows])


def histories():
    c = CatalogClient("index_names")
    for keys in ({"x": 1}, {"first": 1, "second": -1}, {"a_b": Long(-1), "c": Long(1)}):
        c.record("collection_keys_to_index_string", "client.index_name",
                 args={"keys": keys}, name=index_name(keys))
    yield c.finish()

    c = CatalogClient("index_helpers")
    c.indexes()
    c.collections()
    c.insert([{"_id": 1, "x": 1, "y": 8}])
    c.catalog.exists = True
    c.collections()
    c.indexes()
    c.create([{"keys": {"x": 1}, "options": {"unique": True}},
              {"keys": {"y": -1}, "options": {"name": "by_y", "hidden": True}}])
    c.indexes()
    c.remove("x_1")
    c.indexes()
    c.remove()
    c.collections()
    c.indexes()
    yield c.finish()

    c = CatalogClient("database_helpers")
    c.insert([{"_id": 1}])
    c.catalog.exists = True
    c.databases("contract")
    c.databases("catalog_c_not_created")
    yield c.finish()
