"""Fill existing rows or generate absent positions. Check the original data again."""

from dataclasses import replace

from .aggregate_cases import published, run
from .client import Client
from .series_cases import gaps
from .terms import Millis, fail


SORT = {"$sort": {"_id": 1}}
LINEAR = {"method": "linear"}
CARRY = {"method": "locf"}


def fill(outputs, **opts):
    return {"$fill": {**opts, "output": outputs}}


def method(key, how, **opts):
    return [fill({"v": how}, sortBy={key: 1}, **opts), SORT]


def readings():
    return [{"_id": i, "p": p, "x": x, "v": v} for i, (p, x, v) in enumerate([
        (1, 4, 10), (2, 6, 2), (1, 0, 2), (2, 2, 4)], 1)]


def times():
    return [{"_id": i, "p": p, "x": Millis(x * 60000), "v": v} for i, (p, x, v) in enumerate([
        (1, 4, 10), (2, 6, 2), (1, 0, 2), (2, 2, 4)], 1)]


def densify(bounds="partition", step=1, *, unit=None, keys=("p",), field="x"):
    spec = {"field": field, "range": {"bounds": bounds, "step": step}}
    if keys:
        spec["partitionByFields"] = list(keys)
    if unit is not None:
        spec["range"]["unit"] = unit
    return {"$densify": spec}


def combined():
    return [densify(), fill({"v": LINEAR}, sortBy={"x": 1}, partitionByFields=["p"]),
            {"$sort": {"p": 1, "x": 1}}]


def boundaries():
    return [densify("full", step=2, keys=()), {"$sort": {"x": 1}}]


def full():
    return [densify("full", step=2), {"$sort": {"p": 1, "x": 1}}]


def samples():
    return [{"_id": 1, "base": 3}, {"_id": 2, "base": 5, "count": None, "kind": "kept"},
            {"_id": 3, "base": 9, "count": 0, "kind": False}, {"_id": 4, "base": 4, "count": 1, "kind": ""}]


def replace_empty():
    return [fill({"kind": {"value": "default"}, "count": {"value": {"$add": ["$base", 1]}}}), SORT]


def histories():
    from . import grid_cases

    yield from grid_cases.histories()
    yield run("fill_value", samples(), [replace_empty()])
    yield run("fill_linear", gaps(), [method("x", LINEAR, partitionByFields=["part"]),
                                       method("at", LINEAR, partitionBy="$part")])
    yield run("fill_carry", gaps(), [method("x", CARRY, partitionBy="$part"),
                                     [fill({"v": CARRY}, partitionByFields=["part"], sortBy={"x": -1}), SORT]])
    yield run("fill_fields", [{**r, "b": False if r["_id"] == 1 else None, "s": "fixed"} for r in gaps()], [
        [fill({"v": LINEAR, "b": CARRY, "c": {"value": 0}}, sortBy={"x": 1},
              partitionByFields=["part", "s"]), SORT]])
    h = run("fill_order", gaps(), [[fill({"v": how})] for how in (LINEAR, CARRY)])
    yield published(h, "gaps.carry_order", fail(), 2)
    for tag, direction in (("forward", 1), ("reverse", -1)):
        h = run("fill_input_" + tag, gaps(), [
            [{"$sort": {"_id": direction}}, fill({"v": CARRY}), SORT]])
        yield published(h, "gaps.carry_order", fail())
    h = run("fill_target", gaps(), [[fill({"v": spec}, sortBy={"x": 1})]
            for spec in ({"method": "unknown"}, {"method": "locf", "value": 0}, {})])
    yield published(h, "gaps.empty_target", fail(), 3)
    h = run("fill_mixed_target", samples(), [[fill({"kind": {}, "count": {"value": 4}}), SORT]])
    yield published(h, "gaps.empty_target", fail())
    yield run("fill_partition", gaps(), [[fill({"v": {"value": 3}}, partitionByFields=["part"], partitionBy="$part")],
              *[[fill({"v": {"value": 1}}, partitionByFields=[key])] for key in ("$part", 3)]])
    yield run("fill_duplicates", gaps(), [method("x", LINEAR),
              [fill({"v": LINEAR}, sortBy={"x": 1, "_id": 1}, partitionByFields=["part"])]])
    yield run("dense_bounds", readings(), [[densify(bounds, step=2, keys=())]
              for bounds in ([-2, 9], [1, 4], [1, 1], [2, 2])])
    yield run("dense_missing", [*readings(), {"_id": 5, "p": 1, "extra": 3}], [
        [densify("full", keys=())], [densify([-1, 8], step=2, keys=())]])
    yield run("dense_scope", readings(), [[densify()], [densify([1, 4])], boundaries(), combined()])
    yield run("dense_occupied", readings(), [full()])
    controls = [{"_id": i, "p": p, "x": x} for i, (p, x) in enumerate([(0, 0), (1, 0), (2, 10)], 1)]
    yield run("dense_three_partitions", controls, [full()])
    yield run("dense_first", readings()[:1] + readings()[2:], [[densify("full", step=2)]])
    yield run("dense_off_axis", [{"_id": i, "p": p, "x": x} for i, (p, x) in enumerate([
        (1, 600), (1, 750), (1, 950), (2, 1250), (2, 1700)], 1)],
        [[densify("full", 200)], [densify("partition", 200)]])
    yield run("dense_date_occupied", times(), [[densify("full", 2, unit="minute")]])
    yield run("dense_dates", times(), [[densify(unit="minute")],
              [densify([Millis(-60000), Millis(120000)], unit="minute", keys=())]])
    yield run("dense_time_rules", times(), [[densify()], [densify(step=1.5, unit="second")],
              [densify([0, 12], unit="second")]])
    yield run("dense_types", readings(), [[densify(unit="second")],
              [densify([Millis(0), Millis(2000)])], [densify("full", field="$x")]])
    yield run("dense_keys", readings(), [[densify(keys=(k,))] for k in ("$p", 1)])


def clients():
    from . import grid_cases

    yield from grid_cases.clients()
    for name, data, pipelines in (("gap_values", samples(), [replace_empty()]),
                                  ("gap_fill", gaps(), [method("at", LINEAR, partitionBy="$part"),
                                                       method("x", CARRY, partitionByFields=["part"])]),
                                  ("new_rows", readings(), [combined(), boundaries()])):
        c = Client(name)
        c.insert(data, many=True)
        for pipe in pipelines:
            c.aggregate(pipe, batchSize=3 if name == "gap_values" else 7)
        yield c.finish()
    c = Client("dense_occupied")
    c.insert(readings(), many=True)
    c.aggregate(full(), batchSize=5)
    h = c.finish()
    yield replace(h, steps=(h.steps[0], replace(h.steps[1], rules=(*h.steps[1].rules, "client.occupied"))))
