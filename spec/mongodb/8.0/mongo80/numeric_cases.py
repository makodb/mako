"""Numeric type promotion, exact fractional inputs, rounding and date offsets."""

from . import arithmetic_cases, place_cases
from .aggregate_cases import published, run
from .array_cases import project
from .client import Client
from .terms import Long, Millis, fail


def rows():
    return [{"_id": i, "x": v} for i, v in enumerate((-13, Long(-7), 0, 25, 6.5))]


def operations():
    return project(
        add={"$add": ["$x", 1, 2]}, subtract={"$subtract": ["$x", 2]},
        multiply={"$multiply": [3, "$x"]}, divide={"$divide": ["$x", 2]},
        remainder={"$mod": ["$x", 3]}, negative={"$mod": ["$x", -3]},
        mixed={"$mod": ["$x", 3.0]}, wide={"$multiply": ["$x", Long(2)]}, magnitude={"$abs": "$x"})


def rounding():
    return project(even={"$round": ["$x"]}, trimmed={"$trunc": ["$x", 0]},
                   up={"$ceil": "$x"}, down={"$floor": "$x"},
                   tenths={"$round": ["$x", 1]}, cut={"$trunc": ["$x", 1]},
                   tens={"$round": ["$x", -1]}, chop={"$trunc": ["$x", -1]})


def ties():
    return [{"_id": i, "x": v} for i, v in enumerate(
        (10.5, 11.5, -10.5, -11.5, 4.25, -4.75, 25, 35, Long(-25), Long(-35), 0))]


def histories():
    yield from place_cases.histories()
    yield from arithmetic_cases.histories()
    yield run("arithmetic", rows(), [operations()])
    yield run("promotion", [{"_id": 1, "high": 2**31 - 1, "low": -(2**31), "big": Long(2**62)}], [
        project(increment={"$add": ["$high", 1]}, decrement={"$subtract": ["$low", 1]},
                scaled={"$multiply": ["$high", 3]}, wide={"$add": ["$big", "$big"]},
                product={"$multiply": ["$big", 2]}, power={"$pow": [100, 5]}),
    ])
    yield run("ties", ties(), [rounding()])
    yield run("date_millis", [{"_id": 1, "x": Millis(-120), "y": Millis(500)},
                              {"_id": 2, "x": Millis(2**34), "y": Millis(200)}], [
        project(advance={"$add": [5, "$x", Long(15)]}, earlier={"$subtract": ["$x", 500]},
                difference={"$subtract": ["$x", "$y"]}),
    ])
    yield run("powers", [{"_id": 1, "x": 4}, {"_id": 2, "x": 16}, {"_id": 3, "x": 64}], [
        project(square={"$pow": ["$x", 2]}, root={"$sqrt": "$x"}, base2={"$log": ["$x", 2]},
                base10={"$log10": 1000}, ln={"$ln": 1}, exp={"$exp": 0}),
    ])
    yield run("null_numbers", [{"_id": 0}, {"_id": 1, "x": None}], [
        rounding(), project(root={"$sqrt": "$x"}, magnitude={"$abs": "$x"}, power={"$pow": ["$x", 2]},
                            log={"$log": ["$x", 2]}, common={"$log10": "$x"},
                            natural={"$ln": "$x"}, e={"$exp": "$x"}),
    ])
    invalid = [{"$round": ["$v", 1]}, {"$trunc": ["$v", 1]}, {"$round": [5, -20]},
               {"$trunc": [1, 100]}, {"$pow": [0, -2]}, {"$sqrt": [-1]}]
    h = run("invalid_arithmetic", [{"_id": 1, "v": "12"}], [project(n=x) for x in invalid])
    for index in (3, 4):
        h = published(h, "numeric.precision", fail(), index)
    yield h
    yield run("invalid_powers", [{"_id": 1}], [project(n=x) for x in invalid[-2:]])
    for op in ("$round", "$trunc"):
        name = op[1:] + "_place"
        sample = [{"_id": 1, "v": 7}]
        yield run(name + "_inside", sample, [
            project(low={op: ["$v", -19]}, high={op: ["$v", 99]}),
        ])
        for side, place in (("min", -20), ("max", 100)):
            h = run(name + "_" + side, sample, [project(n={op: ["$v", place]})])
            yield published(h, "numeric.precision", fail())
        yield run(name + "_outside", sample, [project(n={op: ["$v", p]}) for p in (-21, 101, Long(-21), Long(101))])
        h = run(name + "_endpoints", [{"_id": i, "v": v} for i, v in enumerate((Long(9), 1.25), 1)],
                [project(lo={op: ["$v", Long(-20)]}, hi={op: ["$v", Long(100)]})])
        yield published(h, "numeric.precision", fail())
    yield run("numeric_folds", [{"_id": 1, "values": [1, 2, 5]}, {"_id": 2, "values": []}], [
        project(doubled={"$map": {"input": "$values", "in": {"$multiply": ["$$this", 2]}}},
                total={"$reduce": {"input": "$values", "initialValue": 0, "in": {"$add": ["$$value", "$$this"]}}}),
    ])


def clients():
    yield from place_cases.clients()
    yield from arithmetic_cases.clients()
    c = Client("numeric")
    c.insert(rows(), many=True)
    c.aggregate(operations(), batchSize=2)
    c.aggregate(rounding(), wrapped=True)
    c.find({}, sort={"_id": 1})
    yield c.finish()
