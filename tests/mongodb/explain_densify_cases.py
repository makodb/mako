"""Internal densification plans preserve typed ranges and sort dependencies."""
from datetime import datetime
from bson import Int64, Decimal128
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import PROJECT, LIMIT, SKIP, SORT, plans
from explain_aggregate_stages_cases import KEY_MATCH, SET
from explain_count_cases import SCHEMAS, prepare
from explain_facets_cases import facet, normalize
from explain_group_stages_cases import COUNT, GROUP

DB = "explain_densify"


def dens(bounds="full", step=1, parts=None, field="n", **options):
    spec = {"field": field, "range": {"bounds": bounds, "step": step, **options}}
    if parts is not None:
        spec["partitionByFields"] = parts
    return {"$densify": spec}


def specs():
    for i, stage in enumerate([
        dens(), dens(parts=["k", "a.b"]), dens("partition", parts=["k"]),
        dens("partition", parts=["k", "a.b"], field="nested.n"), dens(step=Int64(1)),
        dens(step=1.5), dens([0, 19], 2), dens([0.0, 18.0], 1.5, parts=["k"]),
        dens([Int64(1), Int64(24)], Int64(3), field="missing"),
        dens([Decimal128("1"), Decimal128("5")], Decimal128("0.5"), field="missing"),
        dens([datetime(2026, 1, 1), datetime(2026, 1, 4)], unit="day", field="date"),
        dens(step=2.0, unit="hour", parts=["k"], field="d"),
        dens(step=1, unit="day"), dens(field="x"), dens(field="n", parts=["n"]),
    ]):
        for j, start in enumerate([[], [KEY_MATCH], [SORT], [SKIP, LIMIT], [SET], [PROJECT]]):
            yield f"source-{i}-{j}", [*start, stage], {}
        for j, tail in enumerate([[LIMIT], [SKIP, LIMIT], [COUNT], [SET], [GROUP]]):
            yield f"after-{i}-{j}", [stage, *tail], {}
    for i, stage in enumerate([dens(), dens("partition", parts=["k"]), dens([0, 22])]):
        for j, order in enumerate([{"n": 1}, {"n": -1}, {"n": 1, "k": 1}, {"k": 1, "n": 1}]):
            sort = {"$sort": order}
            yield f"sort-{i}-{j}", [stage, sort], {}
            yield f"both-{i}-{j}", [sort, stage, sort, LIMIT], {}
        yield f"facet-{i}", [facet([stage, COUNT], [LIMIT])], {}


def cases():
    for schema in SCHEMAS:
        setup = list(prepare(*schema)) or [{"create": "anchor"}]
        for label, body in plans(schema[0], specs()):
            yield label, setup, body
            setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_densify_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
