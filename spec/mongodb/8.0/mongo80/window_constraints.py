"""Window parser precedence, bounds, ordering and argument constraints."""

from .operator_trials import Subject, aggregate


ROWS = ({"_id": 1, "a": 2, "b": 4}, {"_id": 2, "a": 6, "b": 4})
ASC = {"_id": 1}
MULTI = {"_id": 1, "a": 1}
DOCUMENTS = {"documents": [-1, 1]}
RANGE = {"range": [-1, 1]}


def stages(name, arg, *, order=ASC, bounds=None):
    output = {name: arg}
    if bounds is not None:
        output["window"] = bounds
    spec = {"output": {"result": output}}
    if order is not None:
        spec["sortBy"] = order
    return [{"$setWindowFields": spec}, {"$sort": ASC}]


def ordinary():
    for name in ("$addToSet", "$avg", "$count", "$first", "$last", "$max", "$min", "$push",
                 "$stdDevPop", "$stdDevSamp", "$sum", "$covariancePop", "$covarianceSamp"):
        arg = (["$a", "$b"] if name.startswith("$covariance") else {} if name == "$count"
               else "$b" if name == "$stdDevSamp" else "$a")
        for label, order, bounds, code in (
                ("documents_unsorted", None, DOCUMENTS, 5339901),
                ("range_unsorted", None, RANGE, 5339902),
                ("range_compound", MULTI, RANGE, 5339902),
                ("range_descending", {"_id": -1}, RANGE, 8947401)):
            yield (Subject("window", name, label), stages(name, arg, bounds=bounds),
                   stages(name, arg, order=order, bounds=bounds), "limits.bounds", code)


def implicit():
    for name in ("$documentNumber", "$denseRank", "$rank"):
        for label, order, frame, code in (
                ("unsorted", None, None, 5371602),
                ("compound", MULTI, None, 5371602),
                ("explicit", ASC, DOCUMENTS, 5371601),
                ("precedence", None, DOCUMENTS, 5371601)):
            yield (Subject("window", name, label), stages(name, {}),
                   stages(name, {}, order=order, bounds=frame), "limits.rank", code)

    for name, arg in (("$shift", {"by": 1, "output": "$a", "default": 0}),
                      ("$expMovingAvg", {"input": "$a", "N": 3}),
                      ("$linearFill", "$a"), ("$locf", "$a")):
        yield (Subject("window", name, "explicit"), stages(name, arg), stages(name, arg, bounds=DOCUMENTS),
               "limits.implicit", 9)
        if name in ("$shift", "$expMovingAvg"):
            yield (Subject("window", name, "unsorted"), stages(name, arg), stages(name, arg, order=None),
                   "limits.implicit", 9)

    for name in ("$derivative", "$integral"):
        arg = {"input": "$a"}
        control = stages(name, arg, bounds=DOCUMENTS)
        for label, order in (("unsorted", None), ("compound", MULTI)):
            yield (Subject("window", name, label), control, stages(name, arg, bounds=DOCUMENTS, order=order),
                   "limits.calculus", 9)
        if name == "$derivative":
            yield Subject("window", name, "frame"), control, stages(name, arg), "limits.calculus", 9

    for name in ("$median", "$percentile"):
        arg = {"input": "$a", "method": "approximate"}
        if name == "$percentile":
            arg["p"] = [0.5]
        for label, bounds in (("frame_array", [-1, 1]), ("frame_empty", {"documents": []})):
            yield (Subject("window", name, label), stages(name, arg, bounds=DOCUMENTS),
                   stages(name, arg, bounds=bounds), "limits.quantile", 9)


def n_arguments(name):
    ranked = name in ("$top", "$bottom", "$topN", "$bottomN")
    many = name.endswith("N")
    arg = {"output": "$a", "sortBy": ASC} if ranked else {"input": "$a"}
    if many:
        arg["n"] = 2
    yield "scalar", arg, "not an object", 5788001 if ranked else 5787900 if name in ("$minN", "$maxN") else 5787801
    if many:
        yield "missing_n", arg, {k: arg[k] for k in arg if k != "n"}, 5788003 if ranked else 5787906
        yield "fraction", arg, {**arg, "n": 2.1}, ((5787903, 8070607, 8155711, 8178107) if ranked else
                                                    (5787903, 8070607, 8178107))
        yield "variable", arg, {**arg, "n": "$a"}, ((5787902, 8155720) if ranked else
                                                   (5787902, 8070609, 8070610, 8178113))
        for condition, n in (("negative", -100), ("zero", 0)):
            yield condition, arg, {**arg, "n": n}, ((5787908, 8155708) if ranked else (5787908, 8070608, 8178108))
    else:
        yield "unexpected_n", arg, {**arg, "n": 2}, 5788002
    if ranked:
        yield "no_output", arg, {k: arg[k] for k in arg if k != "output"}, 5788004
        yield "no_order", arg, {k: arg[k] for k in arg if k != "sortBy"}, 5788005
    else:
        yield "no_input", arg, {"n": 2}, 5787907


def selections():
    for name in ("$minN", "$maxN", "$firstN", "$lastN", "$top", "$topN", "$bottom", "$bottomN"):
        for label, arg, invalid, code in n_arguments(name):
            yield (Subject("window", name, label), stages(name, arg, bounds=DOCUMENTS),
                   stages(name, invalid, bounds=DOCUMENTS), "limits.selection", code)


def cases(*, driver):
    for family in (ordinary, implicit, selections):
        for target, valid, invalid, rule, code in family():
            yield aggregate(target, list(ROWS), valid, invalid, rule, code, driver=driver)
