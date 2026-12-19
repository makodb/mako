"""Collation-aware counts, distinct values, and identifier/secondary scans."""

from aggregation_replay import capture_commands, compare_pipeline
from collation_reads_cases import OPTIONS, setup

DB = "collation_commands"


def cases():
    initial = list(setup())
    for i, spec in enumerate(OPTIONS):
        for j, query in enumerate([
            {}, {"a": "A"}, {"a": "d1"}, {"x.v": {"$gte": "a", "$lt": "c"}},
            {"$expr": {"$eq": ["$a", "CAFE"]}}, {"v": {"$in": ["a", "I", "ß"]}},
        ]):
            for k, command in enumerate([
                {"count": "c"}, {"count": "c", "skip": 1, "limit": 2},
                {"distinct": "c", "key": "a"}, {"distinct": "c", "key": "v"},
                {"distinct": "c", "key": "x"},
            ]):
                yield f"operation-{i}-{j}-{k}", initial, {**command, "query": query, "collation": spec}
                initial = []

    for i, spec in enumerate(OPTIONS[:9]):
        yield f"view-count-{i}", [], {"count": "identity_view", "collation": spec}
        yield f"view-distinct-{i}", [], {"distinct": "identity_view", "key": "a", "query": {"_id": 0}, "collation": spec}
    for name, key, idx in [("strings", "_id", "_id_"), ("indexed", "a", "a")]:
        for i, spec in enumerate(OPTIONS[:8]):
            for j, pattern in enumerate(["a", {"$gte": "A", "$lt": "d2"}, {"$in": ["A", "i", "cafe"]}]):
                for k, opts in enumerate([{}, {"hint": idx}, {"hint": {"$natural": 1}}]):
                    common = {"collation": spec, "query": {key: pattern}, **opts}
                    yield f"count-{name}-{i}-{j}-{k}", [], {"count": name, **common}
                    yield f"distinct-{name}-{i}-{j}-{k}", [], {"distinct": name, "key": key, **common}
    for i, spec in enumerate([{}, {"locale": "simple"}, {"locale": "en", "strength": 0},
                              {"locale": "en", "caseFirst": True}, {"locale": "fr_CA", "strength": 1},
                              {"locale": "en_GB"}, {"locale": "es", "version": "5"}]):
        for name in ["missing", "c"]:
            yield f"count-error-{i}-{name}", [], {"count": name, "collation": spec}
            yield f"distinct-error-{i}-{name}", [], {"distinct": name, "key": "a", "collation": spec}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        return capture_commands(address, client, DB, cases())
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def collation_commands_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
