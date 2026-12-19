"""Find ordered index trials using the same data and limits as aggregate."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_sorts_cases import cases as sorted_pipelines
from text_explain_cases import normalize

DB = "explain_find_sorts"


def cases(part=None):
    for label, setup, command in sorted_pipelines(part):
        pipeline = command["explain"]
        body = {"find": pipeline["aggregate"]}
        for stage in pipeline["pipeline"]:
            key, value = next(iter(stage.items()))
            body["filter" if key == "$match" else key.removeprefix("$")] = value
        yield label, setup, {"explain": body, "verbosity": command["verbosity"]}


def capture(address, client, *, part=None):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(part), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_find_sorts_cases(addresses, client, *, part=None):
    return compare_pipeline(addresses, client, lambda addr, factory: capture(addr, factory, part=part))
