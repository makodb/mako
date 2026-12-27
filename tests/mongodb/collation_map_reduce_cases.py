"""MapReduce operation defaults, key grouping and output collection collations."""
from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from collation_indexes_cases import SIMPLE, WEAK, index
from collation_views_cases import locale
from map_reduce_cases import BY_KEY, FINALIZE, MAP, mr

DB = "collation_map_reduce"
NUMERIC = {"locale": "en", "strength": 1, "numericOrdering": True}
TURKISH = {"locale": "tr", "strength": 2}
INPUT = [{"_id": i, "k": k, "n": i + 1}
         for i, k in enumerate(["a", "A", "á", "b", "B", "x2", "X02", "X10", "ı", "i", "I", "İ"])]


def inline():
    for i, default in enumerate([None, WEAK, NUMERIC, TURKISH]):
        name = f"in{i}"
        setup = [{"create": name, **locale(default)}, {"insert": name, "documents": INPUT}]
        for j, spec in enumerate([None, {}, SIMPLE, WEAK, NUMERIC, TURKISH, {"locale": "sv"}]):
            for k, options in enumerate([
                {"query": {"k": "a"}}, {"query": {"k": "x2"}}, {"query": {"k": "i"}},
                {"query": {"k": "I"}, "finalize": FINALIZE}, {"query": {"k": "á"}, "sort": {"_id": -1}},
                {"query": {"k": "absent"}}, {"map": MAP, "query": {"k": {"$in": ["a", "I", "x02"]}}},
                {"map": MAP, "sort": {"k": -1, "_id": 1}, "limit": 2},
                {"map": MAP, "sort": {"k": 1, "_id": 1}, "limit": 4},
                {"map": MAP, "query": {"k": {"$gt": "x2"}}},
            ]):
                yield f"inline-{i}-{j}-{k}", setup, mr(name, **{"map": BY_KEY, **options}, **locale(spec))
                setup = []
    for i, invalid in enumerate([{"locale": "zz"}, {"locale": "en", "strength": 9},
                                  {"locale": 12}, {"locale": "simple", "caseFirst": "off"},
                                  {"numericOrdering": True}]):
        for j, options in enumerate([{}, {"limit": 0}, {"sort": {}}, {"query": {"$bad": True}}]):
            yield f"invalid-{i}-{j}", [], mr("in1", collation=invalid, **options)


def outputs(reads):
    for i, source in enumerate(["in0", "in1"]):
        for j, spec in enumerate([None, SIMPLE, WEAK, NUMERIC]):
            for k, destination in enumerate([None, WEAK, SIMPLE]):
                for mode in ["merge", "reduce", "replace"]:
                    name = f"dst_{i}_{j}_{k}_{mode}"
                    setup = []
                    if destination:
                        setup = [{"create": name, **locale(destination)}, index(name, {"value": 1}),
                                 {"insert": name, "documents": [{"_id": "A", "value": 20},
                                                                  {"_id": "other", "value": 3}]}]
                    query = {"k": "a"} if destination == WEAK else {}
                    yield name, setup, mr(source, map=BY_KEY, out={mode: name}, query=query, **locale(spec))
                    reads.append((name + "-rows", {"find": name, "sort": {"_id": 1}, "batchSize": 2}, []))
                    reads.append((name + "-indexes", {"listIndexes": name}, []))


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            rows = capture_commands(address, client, DB, inline())
            reads = []
            rows += capture_commands(address, client, DB, outputs(reads))
            rows += capture_pipeline(address, client, DB, [], reads)
            return rows
        finally:
            conn.drop_database(DB)


def collation_map_reduce_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
