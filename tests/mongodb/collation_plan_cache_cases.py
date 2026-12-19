"""Cache identity, filter lookup and diagnostics for explicit and inherited locales."""
from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from collation_indexes_cases import SIMPLE, WEAK, index
from collation_views_cases import locale
from plan_cache_filters_cases import CLEAR, READ, RESET, select
from plan_cache_stats_cases import BASE, warm

DB = "collation_plan_cache"
SPECS = [None, SIMPLE, WEAK, {**WEAK, "numericOrdering": False}, {"locale": "en"},
         {"locale": "en", "strength": 3}, {"locale": "fr"}, {**WEAK, "numericOrdering": True}]
QUERY = {"k": "a"}
FILTER = {"k": "A"}
BOUNDS = {"k": {"$gte": "a", "$lte": "z"}}
ROWS = [{"_id": i, "k": [v, chr(110 + i)], "n": 1} for i, v in enumerate("ABCDEFGHIJ")]
STATS = aggregate([BASE, {"$project": {
    "isActive": 1, "createdFromQuery": 1, "indexFilterSet": 1,
    "same": {"$eq": ["$planCacheShapeHash", "$queryHash"]},
}}, {"$sort": {"createdFromQuery.collation.strength": 1}}], 2, "c")


def install(spec):
    return select(["missing"], FILTER, **locale(spec))


def commands():
    yield "initial", [{"create": "c"}], READ
    for i, spec in enumerate(SPECS):
        yield f"set-{i}", [RESET], install(spec)
        yield f"list-{i}", [], READ
        for j, other in enumerate(SPECS):
            clear = {CLEAR: "c", "query": QUERY, **locale(other)}
            yield f"clear-{i}-{j}", [RESET, install(spec), clear], READ
            replace = select([{"k": 1}], QUERY, **locale(other))
            yield f"replace-{i}-{j}", [RESET, install(spec), replace, clear], READ
    for i, spec in enumerate([{}, {"locale": "xx"}, {"locale": "en_US"}, {"locale": "en", "x": 1},
                              {"locale": 1}, {"locale": "en", "strength": 9},
                              {"locale": "simple", "strength": "bad"}, {"locale": "da", "strength": 1}]):
        for j, request in enumerate([install(spec), {CLEAR: "c", "query": QUERY, **locale(spec)},
                                     {"planCacheClear": "c", "query": QUERY, **locale(spec)}]):
            yield f"invalid-{i}-{j}", [RESET], request


def operations(base, i):
    setup = [{"drop": "c"}, {"create": "c", **locale(base)}, {"insert": "c", "documents": ROWS}]
    for j, selected in enumerate(SPECS):
        setup.extend([RESET, install(selected)])
        for k, spec in enumerate(SPECS):
            opts = {"hint": "absent", **locale(spec)}
            for n, request in enumerate([
                {"count": "c", "query": QUERY, **opts},
                {"distinct": "c", "query": QUERY, "key": "n", **opts},
                {"update": "c", "updates": [{"q": QUERY, "u": {"$set": {"n": 1}}, **opts}]},
                {"findAndModify": "c", "query": QUERY, "update": {"$set": {"n": 1}}, **opts},
            ]):
                yield f"op-{i}-{j}-{k}-{n}", setup, request
                setup = []


def reads(i, j):
    for k, spec in enumerate(SPECS):
        for kind in ["find", "aggregate"]:
            yield f"read-{i}-{j}-{k}-{kind}", {**warm(QUERY, kind), **locale(spec), "hint": "absent"}, []


def cache_cases():
    clear = {"planCacheClear": "c"}
    for i, spec in enumerate([None, SIMPLE, WEAK]):
        for kind in ["find", "aggregate"]:
            for j, (a, b) in enumerate([(None, None), (SIMPLE, SIMPLE), (WEAK, WEAK), (None, WEAK),
                                        (WEAK, None), (WEAK, SPECS[3])]):
                setups = [clear, *[{**warm(BOUNDS, kind), **locale(order)} for order in [a, b]]]
                for k, other in enumerate([None, SIMPLE, WEAK, {"locale": "en"}]):
                    name = f"cache-{i}-{kind}-{j}-{k}"
                    changes = [*setups, {**clear, "query": BOUNDS, **locale(other)}]
                    yield i, spec, changes, [(name, STATS, [])]
                name = f"warm-{i}-{kind}-{j}"
                yield i, spec, setups, [(name, STATS, [])]

def mixed():
    for i, base in enumerate([None, WEAK]):
        for kind in ["find", "aggregate"]:
            setup = [{"drop": "c"}, {"create": "c", **locale(base)}, {"insert": "c", "documents": ROWS}]
            for j, spec in enumerate([SIMPLE, WEAK, {"locale": "en"}]):
                setup.append(index("c", {"k": 1}, name=f"x{j}", collation=spec))
            for j, spec in enumerate([None, SIMPLE, WEAK, {"locale": "en"}]):
                setup.extend([{**warm(BOUNDS, kind), **locale(spec)}] * 2)
                yield setup, [(f"mixed-{i}-{kind}-{j}", STATS, [])]
                setup = []
            for j, spec in enumerate([WEAK, None, {"locale": "en"}]):
                shape = select([{"k": 1}], BOUNDS, **locale(spec))
                yield [shape], [(f"invalidate-{i}-{kind}-{j}", STATS, [])]
            for j, spec in enumerate([None, SIMPLE, WEAK, {"locale": "en"}]):
                setup = [{**warm(BOUNDS, kind), **locale(spec)}] * 2
                yield setup, [(f"filtered-{i}-{kind}-{j}", STATS, [])]
            for j, spec in enumerate([None, WEAK, {"locale": "en"}]):
                clear = {CLEAR: "c", "query": BOUNDS, **locale(spec)}
                yield [clear], [(f"release-{i}-{kind}-{j}", STATS, [])]


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            rows = capture_commands(address, client, DB, commands())
            for i, base in enumerate([None, WEAK]):
                rows += capture_commands(address, client, DB, operations(base, i))
                for j, spec in enumerate(SPECS):
                    rows += capture_pipeline(address, client, DB, [RESET, install(spec)], reads(i, j))
            last = None
            for i, base, setup, cases in cache_cases():
                if last != i:
                    setup = [{"drop": "c"}, {"create": "c", **locale(base)},
                             {"insert": "c", "documents": ROWS}, index("c", {"k": 1}), *setup]
                    last = i
                rows += capture_pipeline(address, client, DB, setup, cases)
            for setup, cases in mixed():
                rows += capture_pipeline(address, client, DB, setup, cases)
            return rows
        finally:
            conn.drop_database(DB)


def collation_plan_cache_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
