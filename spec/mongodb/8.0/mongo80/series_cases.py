"""Partition-local covariance, rates, area, smoothing and observation gaps."""

from dataclasses import replace

from .aggregate_cases import run
from .client import Client
from .terms import Contains, Long, Millis, OneOf, SourceReview, ok
from .window_cases import ordered, stage


def pair_data():
    return [{"_id": n, "part": k, "x": x, "y": y} for n, (k, x, y) in enumerate([
        (1, 1, 2), (2, 3, 10), (1, 3, 6), (1, "absent", 1), (2, 5, 4), (2, None, -8),
        (3, 3, 3), (3, 3, 6)], 1)] + [{"_id": 9, "part": 2, "x": 7}]


def covariance():
    return ordered(stage({"p": {"$covariancePop": ["$x", "$y"]}, "s": {"$covarianceSamp": ["$x", "$y"]},
                          "one": {"$covarianceSamp": ["$x", "$y"], "window": {"documents": [0, 0]}}},
                         {"_id": 1}))


def singleton():
    row = {"_id": 1, "x": 2, "y": 3}
    pipeline = ordered(stage({"p": {"$covariancePop": ["$x", "$y"]}}, {"_id": 1}, partition=False))
    h = run("one_covariance", [row], [pipeline])
    setup, step, read = h.steps
    other = ok(cursor=Contains({"id": Long(0), "ns": read.expect.fields["cursor"].fields["ns"],
                                "firstBatch": [{**row, "p": None}]}))
    step = replace(step, review=SourceReview("window.covariance_single", other),
                   expect=OneOf((step.expect, other)))
    return replace(h, steps=(setup, step, read))


def samples(scale=60000):
    return [{"_id": i, "part": part, "x": x, "at": Millis(x * scale), "v": value}
            for i, (part, x, value) in enumerate([
                (1, 2, 8), (1, 0, 2), (2, 0, 10), (2, 4, 6), (1, 4, 4), (2, 2, 8), (1, 6, 6)], 1)]


def curve(key, **opts):
    operands = {"input": "$v", **opts}
    return ordered(stage({"slope": {"$derivative": operands, "window": {"documents": [-1, 1]}},
                          "area": {"$integral": operands},
                          "running": {"$integral": operands, "window": {"documents": ["unbounded", "current"]}}},
                         {key: 1}))


def average():
    return ordered(stage({"byN": {"$expMovingAvg": {"input": "$v", "N": 3}},
                          "byAlpha": {"$expMovingAvg": {"input": "$v", "alpha": 0.5}},
                          "slow": {"$expMovingAvg": {"input": "$v", "alpha": 0.25}}},
                         {"x": 1}))


def rides():
    observations = (1295.1, 1295.63, 1296.25, 1296.76)
    return [{"_id": 2 * part + i, "part": part, "at": Millis(30000 * (part + i)), "v": v}
            for part in range(3) for i, v in enumerate(observations[part:part + 2])]


def speeds():
    return ordered(stage({"mph": {"$derivative": {"input": "$v", "unit": "hour"},
                                  "window": {"documents": [-1, 1]}}}, {"at": 1}))


def gaps():
    return [{"_id": i, "part": part, "x": x, "at": Millis(1000 * x), **({} if v == "absent" else {"v": v})}
            for i, (part, x, v) in enumerate([
                (1, 1, 0), (1, 3, "absent"), (2, 0, 8), (1, 0, None), (1, 2, None),
                (2, 1, None), (2, 2, 2), (1, 4, None), (1, 5, 10), (1, 6, None),
                (3, 0, None), (3, 1, None)], 1)]


def fill(key):
    return ordered(stage({"linear": {"$linearFill": "$v"}, "carried": {"$locf": "$v"}}, {key: 1}))


def histories():
    yield run("covariance", pair_data(), [covariance()])
    yield singleton()
    yield run("series_curves", samples(), [curve("x"), curve("at", unit="minute")])
    yield run("series_hour", samples(900000), [curve("at", unit="hour")])
    yield run("series_speed", rides(), [speeds()])
    yield run("series_smooth", samples(), [average()])
    yield run("series_skip", [{"_id": i, "part": 1, "x": i, **({} if i == 3 else {"v": x})}
              for i, x in enumerate((4, None, "n", 0, 8), 1)], [average()])
    yield run("series_fill", gaps(), [fill("x"), fill("at")])
    yield run("series_locf", [{"_id": i, "x": i, **({} if i == 0 else {"v": x})}
              for i, x in enumerate((0, None, False, None, "current", None))], [
                  ordered(stage({"last": {"$locf": "$v"}}, {"x": 1}, partition=False))])
    for label, spec in (("derivative", {"$derivative": {"input": "$v"}}),
                        ("both", {"$expMovingAvg": {"input": "$v", "N": 3, "alpha": 0.25}}),
                        ("neither", {"$expMovingAvg": {"input": "$v"}}),
                        ("unit", {"$integral": {"input": "$v", "unit": "hour"}}),
                        ("slope", {"$derivative": {"input": "$v", "unit": "day"},
                                   "window": {"documents": [-1, 1]}})):
        yield run("series_error_" + label, samples(), [ordered(stage({"bad": spec}, {"x": 1}))])
    yield run("series_no_order", gaps(), [ordered(stage({"bad": {"$linearFill": "$v"}}))])


def clients():
    for name, data, pipelines in (("covariance", pair_data(), [covariance()]),
                                  ("ride_speed", rides(), [speeds()]),
                                  ("curve", samples(), [curve("x"), curve("at", unit="minute"), average()]),
                                  ("fill", gaps(), [fill("at"), fill("x")])):
        c = Client(name)
        c.insert(data, many=True)
        for pipe in pipelines:
            c.aggregate(pipe, batchSize=5)
        yield c.finish()
