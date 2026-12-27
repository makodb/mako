"""Cardinality and membership obligations without a random seed or a reference trace."""

from .aggregate_cases import published, run
from .client import Call, Client
from .model import Model
from .terms import Long, Step, fail


def population():
    return [{"_id": n, "group": n % 2, "data": [n, 8 - n]} for n in range(9)]


def draw(n):
    return {"$sample": {"size": n}}


def rate(p):
    return {"$match": {"$sampleRate": p}}


def even():
    return {"$match": {"group": 0}}


def samples(n):
    return [{"_id": i, "group": i % 2, "data": [i, n - i]} for i in range(n)]


def batches():
    # Cross both public thresholds with a first-stage sample. No
    # distribution or execution plan is inferred from a set of rows.
    for n, draw_size, batch in ((100, 4, 3), (101, 4, 3), (120, 5, 2), (120, 6, 4),
                                (120, 7, 2), (1000, 10, 4)):
        yield f"sample_{n}_{draw_size}", samples(n), [draw(draw_size)], batch
    yield "sample_filtered", samples(120), [even(), draw(Long(5))], 2
    yield "sample_oversize", population(), [draw(10)], 4
    yield "sample_composed", population(), [draw(7), draw(5)], 2
    yield "sample_rate_one", population(), [rate(1.0)], 4


def paged(name, rows, stages, size):
    c = "page_" + name
    m = Model(name, c)
    m.issue({"insert": c, "documents": rows}, sequence="documents")
    handle = m.issue({"aggregate": c, "pipeline": stages, "cursor": {"batchSize": size}})
    while handle is not None:
        handle = m.issue({"getMore": handle, "collection": c, "batchSize": size})
    m.issue({"find": c, "sort": {"_id": 1}, "batchSize": 1024})
    return m.finish()


def interleaved():
    c = "dual_samples"
    m = Model("sample_interleaved", c)
    m.issue({"insert": c, "documents": population()}, sequence="documents")
    opened = []
    for initial in (0, 2):
        opened.append(m.issue({"aggregate": c, "pipeline": [draw(5)], "cursor": {"batchSize": initial}}))
    while opened:
        old = opened.pop(0)
        more = m.issue({"getMore": old, "collection": c, "batchSize": 2})
        if more is not None:
            opened.append(more)
    m.issue({"find": c, "sort": {"_id": 1}})
    return m.finish()


SIZES = (1, 1.0, Long(1), 2, 2.0)


def fraction_client():
    from .operator_trials import failure, server_failure, simple_command

    c = Client("random_size_fraction")
    c.insert(population(), many=True)
    for n in SIZES:
        c.aggregate([draw(n)])
    body = {"aggregate": c.collection, "pipeline": [draw(1.5)], "cursor": {}, "$db": "contract"}
    step = Step(("sample.fraction",), body, failure(None))
    request, started = simple_command(step, "standalone")
    c.calls.append(Call(("client.monitor", "client.sample_fraction"), "aggregate", request,
                        server_failure(step.expect, started)))
    c.find({}, sort={"_id": 1})
    return c.finish()


def histories():
    from . import sample_series

    yield sample_series.history()
    yield interleaved()
    for case in batches():
        yield paged(*case)
    yield run("random_count", population(), [[draw(n)] for n in (1, 3, 9)])
    yield run("random_filter", population(), [[even(), draw(n)] for n in (2, 5)])
    yield run("random_fraction", population(), [[even(), rate(p)] for p in (0.0, 1.0, 0.25)])
    yield published(run("random_size_zero", population(), [[draw(0)]]), "sample.zero", fail())
    yield run("random_size_invalid", population(), [[draw(n)] for n in (-1, -1.0, Long(-1))])
    yield run("random_shape", population(), [[{"$sample": s}] for s in
              ("string", {"size": "one"}, {"size": 1, "extra": 5}, {})])
    yield run("random_oversize", population(), [[draw(10)], [even(), draw(Long(6))], [draw(9.0)]])
    yield run("random_repeated", population(), [[draw(9), draw(1)], [draw(5), draw(2), draw(6)],
                                                 [even(), draw(3), draw(4)]])
    yield run("random_size_integral", population(), [[draw(n)] for n in SIZES])
    yield run("random_size_fraction", population(), [[draw(1.5)]])
    yield run("random_rate_invalid", population(), [[rate(-0.1)], [rate(1.5)]])


def clients():
    from . import sample_series

    yield sample_series.client()
    yield fraction_client()
    for name, rows, stages, size in batches():
        cursor = Client(name)
        cursor.insert(rows, many=True)
        cursor.aggregate(stages, batchSize=size)
        cursor.find({}, sort={"_id": 1}, batchSize=1024)
        yield cursor.finish()
    c = Client("sample_members")
    c.insert(population(), many=True)
    for stage in (draw(3), rate(0.0), rate(1.0), rate(0.4)):
        c.aggregate([even(), stage])
    c.find({}, sort={"_id": 1})
    yield c.finish()
