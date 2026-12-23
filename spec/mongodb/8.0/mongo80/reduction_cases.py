"""Operand boundaries, numeric widths, BSON ordering and standard deviations."""

from dataclasses import replace

from .aggregate_cases import published, run
from .array_cases import project
from .client import Client, ComparedCall
from .conversion_cases import docs
from .terms import Contains, Elements, Kind, Long, Millis, Number, ObjectId, Step, Timestamp, WindowExecution, ok
from .window_cases import ordered, stage


def totals():
    return docs([1, 2, 3], [Long(3), 1], [1, 1.5, "a", False, None, [400]],
                [], [None, "x", True, [1, 2]], [0.5, -1.5], [2**31 - 1, 1], [-(2**31), -2])


def sums():
    return project(total={"$sum": "$v"}, mean={"$avg": "$v"},
                   listTotal={"$sum": [1, "$v", 2]}, listMean={"$avg": [1, "$v", 2]})


def extremes():
    return docs([None, 1, 9, -3], [None, "xyz", "ab"], [None, None], [],
                [Long(1), -1, 2.5], [False, True, 8], [4, "abc", 12], [[6, 1], [2, 9]])


def edges():
    return project(low={"$min": "$v"}, high={"$max": "$v"})


def deviations():
    return [{"_id": n, "p": p, "s": s} for n, (p, s) in enumerate([
        ([1, 3], [1, 2, 3]), ([2, "ignored", 6, None], [None, 2, 4, False, 6]),
        ([Long(3)], [Long(3)]), ([], []), ([None, "n"], [None, True]),
        ([1.5, 2.5], [1.5, 2.0, 2.5]), ([0, 0], [0, 0, 0])], 1)]


def arrays():
    return project(pop={"$stdDevPop": "$p"}, sample={"$stdDevSamp": "$s"})


def groups():
    return [
        {"_id": 1, "part": 1, "p": 2, "s": Long(1)},
        {"_id": 2, "part": 1, "p": 6, "s": 2}, {"_id": 3, "part": 1, "p": "x", "s": 3},
        {"_id": 4, "part": 2, "p": 1.5, "s": 1.5}, {"_id": 5, "part": 2, "p": 2.5, "s": 2.0},
        {"_id": 6, "part": 2, "s": 2.5}, {"_id": 7, "part": 3, "p": 10, "s": 8},
        {"_id": 8, "part": 4, "p": False, "s": "absent"}, {"_id": 9, "part": 4, "s": None},
    ]


def statistics():
    return {"pop": {"$stdDevPop": "$p"}, "sample": {"$stdDevSamp": "$s"}}


def grouped():
    return [{"$group": {"_id": "$part", **statistics()}}, {"$sort": {"_id": 1}}]


def window():
    return ordered(stage({**statistics(), "one": {"$stdDevSamp": "$s", "window": {"documents": [0, 0]}}},
                         {"_id": 1}))


def sliding():
    return ordered(stage({"adjacent": {"$stdDevPop": "$p", "window": {"documents": [-1, 0]}},
                          "prior": {"$stdDevPop": "$p", "window": {"documents": [-1, -1]}}},
                         {"_id": 1}))


def manual_rows():
    """Independently evaluate the two bounded document frames in the published double type."""
    numeric = (int, Long, float)
    previous, output = {}, []
    for row in groups():
        key, current = row["part"], row.get("p")
        prior = previous.get(key)
        values = [x for x in (prior, current) if type(x) in numeric]
        adjacent = abs(values[0] - values[-1]) / 2 if values else None
        output.append({**row, "adjacent": adjacent, "prior": 0.0 if type(prior) in numeric else None})
        previous[key] = current
    return output


def engine_controls():
    key = "internalQueryFrameworkControl"
    wire = ("wire.frame", "wire.body")
    for control in ("forceClassicEngine", "trySbeEngine"):
        h = run("window_" + control, groups(), [sliding()])
        insert, query, read = h.steps
        set_mode = Step((*wire, "window.engine"), {"setParameter": 1, key: control, "$db": "admin"}, ok())
        verify = Step((*wire, "window.engine"), {"getParameter": 1, key: 1, "$db": "admin"}, ok(**{key: control}))
        body = dict(query.request)
        db = body.pop("$db")
        if control == "forceClassicEngine":
            exported = Contains({"$_internalSetWindowFields": Contains({"output": Contains(
                {"adjacent": Kind.DOCUMENT, "prior": Kind.DOCUMENT})}), "nReturned": Number(len(groups()), True)})
            plan = ok(stages=Elements(Kind.DOCUMENT, 1, some=exported))
            classic = ok(cursor=Contains({"id": Long(0), "ns": db + "." + body["aggregate"],
                                          "firstBatch": manual_rows()}))
            rules = tuple("window.classic_zero" if rule == "window.removable_zero" else rule for rule in query.rules)
            query = replace(query, rules=rules, expect=classic)
        else:
            plan = ok(executionStats=Contains({"nReturned": Number(len(groups()), True),
                                               "executionStages": WindowExecution(len(groups()))}))
            query = published(h, "window.single_deviation", manual_rows()).steps[1]
        explain = Step((*wire, "window.engine_plan"), {"explain": body, "verbosity": "executionStats", "$db": db}, plan)
        yield replace(h, steps=(insert, set_mode, verify, explain, query, read))


def histories():
    yield run("array_totals", totals(), [sums()])
    yield run("array_extremes", extremes(), [edges()])
    yield run("list_missing", [{"_id": 1, "x": 4, "y": -2}, {"_id": 2, "x": None}, {"_id": 3, "y": 2}], [
        project(**{op: {"$" + op: ["$x", "$y", "$z"]} for op in ("min", "max", "avg", "sum")})])
    yield run("list_arrays", docs([4, 2], [2, 20], [1, 0]), [
        project(low={"$min": ["$v", [2, 9]]}, high={"$max": ["$v", [2, 9]]},
                number={"$min": [4, "$v"]}, array={"$max": [4, "$v"]})])
    yield run("list_types", docs(ObjectId(bytes(12)), Millis(0), Timestamp(1), True, "z"), [
        project(low={"$min": [2, "$v"]}, high={"$max": [2, "$v"]})])
    yield run("array_std", deviations(), [arrays()])
    yield run("list_std", docs(8, 12, 30), [
        project(pop={"$stdDevPop": ["$v", {"$add": ["$v", 2]}, "ignored", "$none", [9, 0]]},
                sample={"$stdDevSamp": ["$v", {"$add": ["$v", 4]}, {"$add": ["$v", 2]}, None]})])
    yield run("group_std", groups(), [grouped()])
    yield run("window_std", groups(), [window()])
    yield published(run("window_std_single", groups(), [sliding()]), "window.single_deviation", manual_rows())
    yield from engine_controls()


def clients():
    for name, data, stages in (("array_totals", totals(), [sums()]), ("extremes", extremes(), [edges()]),
                                ("array_std", deviations(), [arrays()]), ("group_std", groups(), [grouped(), window()])):
        c = Client(name)
        c.insert(data, many=True)
        for pipeline in stages:
            c.aggregate(pipeline, batchSize=5)
        yield c.finish()
    c = Client("bounded_deviation")
    c.insert(groups(), many=True)
    c.aggregate(sliding(), batchSize=5)
    h = c.finish()
    call = replace(h.steps[1], rules=(*h.steps[1].rules, "client.removable_zero"))
    yield replace(h, steps=(h.steps[0], ComparedCall.alongside(
        call, "client.single_deviation", Contains({"rows": manual_rows()}))))
