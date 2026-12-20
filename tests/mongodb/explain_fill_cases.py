"""Fill rewrites, source sorts, computed partitions and small returned batches."""
from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from explain_aggregate_cases import LIMIT, SKIP, PROJECT, SORT, plans
from explain_aggregate_stages_cases import KEY_MATCH, SET
from explain_count_cases import prepare
from explain_facets_cases import facet
from explain_group_stages_cases import COUNT
from explain_windows_cases import EXPR, K, N, SCANS, normalize

DB = "explain_fill"
VALUE = {"y": {"value": 0}}
LOCF = {"m": {"method": "locf"}}
LINEAR = {"m": {"method": "linear"}}
MIXED = {**LINEAR, "prev": {"method": "locf"}, "other": {"value": "$m"}}
ROWS = [{"_id": j, "k": j % 3, "n": j, "p": {"v": j % 5},
         **({"m": j * j} if j % 5 == 0 else {}), **({"prev": j} if j % 2 else {})}
        for j in reversed(range(40))]


def fill(out=LOCF, order=N, **options):
    sort = {} if order is None else {"sortBy": order}
    return {"$fill": {**options, **sort, "output": out}}


def partitions():
    yield {}
    for part in ["$k", "$$ROOT.k", "$p.v", EXPR, {"g": "$k"}, {"$literal": "all"}]:
        yield {"partitionBy": part}
    for fields in [[], ["k"], ["k", "n"], ["p.v", "k"]]:
        yield {"partitionByFields": fields}


def specs():
    for i, output in enumerate([VALUE, LOCF, LINEAR, MIXED]):
        for j, partition in enumerate(partitions()):
            yield f"part-{i}-{j}", [fill(output, **partition)], {}
        for j, sort in enumerate([None, K, {"n": -1}, {"k": 1, "n": 1}]):
            yield f"sort-{i}-{j}", [fill(output, sort)], {}
    for i, item in enumerate([
        fill(VALUE), fill(), fill(MIXED, partitionBy="$k"),
        fill(LOCF, partitionByFields=["k"]), fill(LINEAR, partitionBy=EXPR),
    ]):
        for j, prefix in enumerate([[SET], [KEY_MATCH], [LIMIT], [SORT, LIMIT], [PROJECT]]):
            yield f"pre-{i}-{j}", [*prefix, item], {}
        for j, suffix in enumerate([[SET], [SKIP, LIMIT], [KEY_MATCH], [COUNT], [PROJECT], [SORT]]):
            yield f"post-{i}-{j}", [item, *suffix], {}
        yield f"branch-{i}", [facet([item, LIMIT])], {}


def cases():
    for schema in SCANS:
        setup = list(prepare(*schema)) or [{"create": "anchor"}]
        for label, body in plans(schema[0], specs()):
            yield label, setup, body
            setup = []


def results():
    for i, output in enumerate([VALUE, LOCF, LINEAR, MIXED]):
        for j, part in enumerate(partitions()):
            for size in [1, 4, 17]:
                yield f"read-{i}-{j}-{size}", aggregate([fill(output, **part)], size, "r"), []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            rows = capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
            rows.extend(capture_pipeline(address, client, DB, [{"insert": "r", "documents": ROWS}], results()))
            return rows
        finally:
            conn.drop_database(DB)


def explain_fill_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
