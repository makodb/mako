"""Per-index comparisons and named deletion on equal keys, through libmongoc."""

from .catalog_client import CatalogClient, index_name
from .catalog_declarations import index
from .collation_catalog import effective, en
from .terms import Bag, Contains, Kind, Number, ok, require

SUITE = "collated-indexes"
KEY = {"word": 1}
GENERATED = index_name(KEY)
CUSTOM = "sensitive"
STRENGTH = {GENERATED: 2, CUSTOM: 3}
ROWS = [{"_id": 1, "word": "foo"}, {"_id": 2, "word": "FOO"}, {"_id": 3, "word": "bar"}]


def mode(name):
    return en(strength=STRENGTH[name])


def listing(c, active):
    rows = [index(collation=effective(mode(GENERATED)))]
    for name in active:
        rows.append(index({"name": name, "key": KEY}, collation=effective(mode(name))))
    c.record("collection_find_indexes_with_opts", "client.collated_list",
             {"listIndexes": c.collection, "cursor": {}}, rows=Bag(rows))


def lookup(c, name, *, inherit=False, removed=False, invalid=None):
    require(not inherit or name == GENERATED, "only the generated name uses the collection default")
    opts = {"hint": name, "sort": {"_id": 1}}
    if not inherit:
        opts["collation"] = mode(name) if invalid is None else invalid
    selector = {"word": "foo"}
    cmd = {"find": c.collection, "filter": selector, **opts}
    rows = ROWS[:2] if STRENGTH[name] == 2 else ROWS[:1]
    rule, extra = "client.collated_hint", {}
    if removed or invalid is not None:
        rows = []
        rule = "client.collated_removed" if removed else "client.collated_forward"
        extra = {"success": False, "error": Contains({"domain": "server", "code": Kind.POSITIVE,
                                                      "message": Kind.NONEMPTY})}
    c.call("find_with_opts", {"filter": selector, "opts": opts}, (rule,), [cmd], rows=rows,
           absent=("collation",) if inherit else (), **extra)


def seed(c):
    opts = {"collation": mode(GENERATED)}
    c.record("database_create_collection", "client.collated_collection", {"create": c.collection, **opts},
             args={"opts": opts}, name=c.collection)
    c.catalog.exists = True
    c.insert(ROWS, many=True)


def build(c, names, active):
    require(names and not set(names).intersection(active), "add distinct index names")
    models, specs = [], []
    for name in names:
        options = {"name": name, "collation": mode(name)} if name == CUSTOM else {}
        models.append({"keys": KEY, "options": options})
        specs.append({"key": KEY, "name": name, **options})
    before = 1 + len(active)
    active.extend(names)
    c.record("collection_create_indexes_with_opts", "client.collated_build",
             {"createIndexes": c.collection, "indexes": specs}, args={"models": models},
             reply=ok(numIndexesBefore=Number(before, True), numIndexesAfter=Number(1 + len(active), True)))
    listing(c, active)


def pair(first, remove, batch):
    require(first in STRENGTH and remove in STRENGTH and type(batch) is bool, "collated pair schedule")
    order = [first, *(n for n in STRENGTH if n != first)]
    label = "batch" if batch else "each"
    c = CatalogClient(f"collated_indexes_{label}_{first}_{remove}")
    seed(c)
    active = []
    for names in ([order] if batch else [[name] for name in order]):
        build(c, names, active)
    lookup(c, GENERATED, inherit=True)
    for name in order:
        lookup(c, name)
    c.call("drop_index_with_opts" if batch else "drop_index", {"index": remove}, ("client.collated_drop",),
           [{"dropIndexes": c.collection, "index": remove}])
    active.remove(remove)
    listing(c, active)
    survivor, = active
    lookup(c, remove, removed=True)
    lookup(c, survivor)
    c.remove()
    return c.finish()


def forward():
    c = CatalogClient("collated_indexes_forward")
    seed(c)
    build(c, [GENERATED], [])
    for invalid in (en(unknown="field"), en(strength="garbage"), en(caseFirst="invalid")):
        lookup(c, GENERATED, invalid=invalid)
        lookup(c, GENERATED)
    listing(c, [GENERATED])
    c.remove()
    return c.finish()


def clients():
    for first in STRENGTH:
        for remove in STRENGTH:
            for batch in (False, True):
                yield pair(first, remove, batch)
    yield forward()
