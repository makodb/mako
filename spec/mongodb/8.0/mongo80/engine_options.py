"""Logical storage declarations on the public create and index APIs."""

from . import stable
from .catalog_client import CatalogClient, index_name
from .model import Model
from .terms import Bag, Contains, Long, Number, Step, fail, ok, require


def engine_option(value):
    if type(value) is not dict or set(value) != {"wiredTiger"} or type(value["wiredTiger"]) is not dict:
        return False
    require(value["wiredTiger"] == {"configString": "block_compressor=zlib"}, "only the published compressor")
    return True


def valid(options):
    require(options and set(options) <= {"storageEngine", "indexOptionDefaults"}, "storage options only")
    if "storageEngine" in options and not engine_option(options["storageEngine"]):
        return False
    if "indexOptionDefaults" in options:
        defaults = options["indexOptionDefaults"]
        return (type(defaults) is dict and set(defaults) == {"storageEngine"}
                and engine_option(defaults["storageEngine"]))
    return True


def index_rows(spec):
    rows = [Contains({"key": {"_id": 1}, "name": "_id_"}, ("ns",))]
    if spec:
        rows.append(Contains(spec, ("ns",)))
    return Bag(rows)


class Options:
    def __init__(self, name):
        self.m = Model("engine_" + name, "users", "catalog_engine_" + name)
        self.options = None
        self.index = None

    def send(self, command, expected, *rules):
        self.m.steps.append(Step(("wire.body", "wire.frame", *rules),
                                 {**command, "$db": self.m.database}, expected))

    def create(self, options, strict=False):
        require(self.options is None or options == self.options, "unchanged declaration")
        cmd = {"create": self.m.collection, **options}
        if strict:
            require(valid(options) and len(options) == 1, "one strict restriction")
            self.send({**cmd, **stable.STRICT}, stable.error("api.strict"), "engine.strict")
        elif not valid(options):
            self.send(cmd, fail(), "engine.invalid")
        else:
            self.options = options
            self.m.state.catalog.exists = True
            self.send(cmd, ok(), "engine.create")

    def list(self):
        name = self.m.collection
        rows = []
        if self.options:
            rows.append(Contains({"name": name, "type": "collection", "options": Contains(self.options)}))
        cursor = Contains({"id": Long(0), "ns": self.m.database + ".$cmd.listCollections", "firstBatch": rows})
        self.send({"listCollections": 1, "filter": {"name": name}}, ok(cursor=cursor), "engine.catalog")

    def build(self, keys, options):
        require(self.options and self.index is None, "first secondary build")
        spec = {"key": keys, "name": index_name(keys), **options}
        cmd = {"createIndexes": self.m.collection, "indexes": [spec]}
        if valid(options):
            self.index = spec
            self.send(cmd, ok(numIndexesBefore=Number(1, True), numIndexesAfter=Number(2, True)),
                      "engine.index", "catalog.build")
        else:
            self.send(cmd, fail(), "engine.invalid")

    def indexes(self):
        name = self.m.collection
        cursor = Contains({"id": Long(0), "ns": self.m.database + "." + name, "firstBatch": index_rows(self.index)})
        self.send({"listIndexes": name}, ok(cursor=cursor), "engine.index")


def lifecycle(vector, restart=False):
    s = Options("restart" if restart else "explicit")
    opts = vector["indexOptions"]
    config = {**opts, "indexOptionDefaults": opts}
    s.create(config)
    m = s.m
    m.issue({"insert": m.collection, "documents": [{"_id": 1, "hello": 23}]})
    s.create(config)
    s.build(vector["keys"], opts)
    if restart:
        m.issue({"fsync": 1, "lock": False})
    m.issue({"find": m.collection, "filter": {"hello": 23}}, reopen_before=restart)
    s.list()
    s.indexes()
    return m.finish()


def histories(vector):
    yield lifecycle(vector)
    engine = vector["indexOptions"]
    for name, options in (("collection", engine), ("default", {"indexOptionDefaults": engine})):
        s = Options(name)
        s.create(options, strict=True)
        s.list()
        s.create(options)
        s.list()
        yield s.m.finish()
    broken = {"storageEngine": {"wiredTiger": "block_compressor=zlib"}}
    for name, options in (("engine", broken), ("nested", {"indexOptionDefaults": broken}),
                          ("default", {"indexOptionDefaults": {"storageEngine": 1}})):
        s = Options("bad_" + name)
        s.create(options)
        s.list()
        if name in ("default", "nested"):
            s.create({"indexOptionDefaults": engine})
            s.list()
        yield s.m.finish()
    s = Options("bad_index")
    s.create(engine)
    s.build(vector["keys"], broken)
    s.indexes()
    s.build(vector["keys"], engine)
    s.indexes()
    yield s.m.finish()


def clients(vector):
    require(vector["indexPrerequisite"] == "wiredTiger", "explicit native prerequisite")
    c = CatalogClient("engine_create")
    opts = vector["options"]
    require(engine_option(opts["storageEngine"]) and opts["capped"] is True, "driver collection example")
    c.record("database_create_collection", "client.engine_create", {"create": c.collection, **opts},
             args={"opts": opts}, name=c.collection)
    c.record("collection_drop_with_opts", "client.engine_create", {"drop": c.collection})
    yield c.finish()

    c = CatalogClient("engine_index")
    c.insert([{"_id": 1, "hello": 2}])
    keys, options = vector["keys"], vector["indexOptions"]
    require(valid(options), "driver index example")
    spec = {"key": keys, "name": index_name(keys), **options}
    c.record("collection_create_indexes_with_opts", "client.engine_index",
             {"createIndexes": c.collection, "indexes": [spec]},
             args={"models": [{"keys": keys, "options": options}]},
             reply=ok(numIndexesBefore=Number(1, True), numIndexesAfter=Number(2, True)))
    c.record("collection_find_indexes_with_opts", "client.engine_index",
             {"listIndexes": c.collection, "cursor": {}}, rows=index_rows(spec))
    yield c.finish()
