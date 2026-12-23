"""Cardinality and membership obligations without a random seed or a reference trace."""

from .aggregate_cases import published, run
from .client import Client
from .terms import Long, fail


def population():
    return [{"_id": n, "group": n % 2, "data": [n, 8 - n]} for n in range(9)]


def draw(n):
    return {"$sample": {"size": n}}


def rate(p):
    return {"$match": {"$sampleRate": p}}


def even():
    return {"$match": {"group": 0}}


def histories():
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
    yield run("random_size_fraction", population(), [[draw(1.5)]])
    yield run("random_rate_invalid", population(), [[rate(-0.1)], [rate(1.5)]])


def clients():
    c = Client("sample_members")
    c.insert(population(), many=True)
    for stage in (draw(3), rate(0.0), rate(1.0), rate(0.4)):
        c.aggregate([even(), stage])
    c.find({}, sort={"_id": 1})
    yield c.finish()
