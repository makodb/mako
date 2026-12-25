"""Paired expression cases whose expected rejections follow from the evaluator."""

from . import date_readings
from .angles import OPS as ANGLES
from .array_cases import project
from .binary_cases import trials as binary_trials
from .conversion_cases import finite_trials, nonfinite_trials
from .calendar import DATES, ISO, TIME
from .expression_constraints import ARGS, ROW
from .operator_trials import WIRE, Subject, aggregate, calculated, population, reject
from .placement import cursor
from .sampling_cases import rate
from .scripting import SCALE
from .terms import Regex, Step, Timestamp


def numbers():
    for name in ("$abs", "$ceil", "$floor"):
        yield name, "text", "$a", "$s", "directed.operand"
    for name in ("$round", "$trunc"):
        yield name, "arity", ["$a", 0], ["$a", 0, 0], "places.arity"
        yield name, "text", ["$a", 0], ["$s", 0], "numeric.operand"
    for name in ANGLES:
        # Use exact anchors. The inverse cosine and inverse hyperbolic
        # cosine both return 0 at 1. The remaining controls use 0.
        if name == "$atan2":
            for label, args in (("first", ["$s", 1]), ("second", [0, "$s"])):
                yield name, label, [0, 1], args, "angle.type"
        else:
            value = 1 if name in ("$acos", "$acosh") else 0
            yield name, "text", value, "$s", "angle.type"
    for name in ("$asin", "$acos", "$atanh"):
        for label, bound in (("below", -1.25), ("above", 1.25)):
            yield name, label, 1 if name == "$acos" else 0, bound, "angle.interval"
    yield "$acosh", "below", 1, 0, "angle.acosh"
    for name in ("$add", "$multiply", "$divide", "$subtract"):
        base = ["$b", "$a"]
        for label, args in (("left", ["$s", "$a"]), ("right", ["$b", "$s"])):
            yield name, label, base, args, "arithmetic.operand"
    yield "$add", "two_dates", ["$when", "$a"], ["$when", "$when"], "arithmetic.two_dates"
    for name, rule in (("$divide", "arithmetic.zero"), ("$mod", "modulus.zero")):
        for label, zero in (("integer", 0), ("negative_zero", -0.0)):
            yield name, label, ["$b", "$a"], ["$b", zero], rule
    yield "$pow", "negative", [0, 2], [0, -2], "numeric.power"
    yield "$sqrt", "negative", [1], [-1], "numeric.sqrt"
    for name in ("$bitAnd", "$bitOr", "$bitXor", "$bitNot"):
        for label, value in (("string", "$s"), ("double", 2.0)):
            if name == "$bitNot":
                yield name, label, "$a", value, "bits.type"
            else:
                yield name, label, ["$b", "$a"], ["$b", value], "bits.type"


def arrays():
    for name in ("$firstN", "$lastN", "$minN", "$maxN"):
        spec = {"input": "$x", "n": 2}
        for label, count in (("negative", -1), ("zero", 0)):
            yield name, label, spec, {**spec, "n": count}, "selection.count"
        yield name, "scalar", spec, {**spec, "input": "$a"}, "selection.input"
    for name in ("$percentile", "$median"):
        spec = {"input": "$x", "method": "approximate"}
        if name == "$percentile":
            spec.update(p=[0.5])
            for label, p in (("below", -0.1), ("above", 1.1), ("text", "x")):
                yield name, label, spec, {**spec, "p": [p]}, "quantile.probability"
        yield name, "method", spec, {**spec, "method": "exact"}, "quantile.method"

    for name in ("$size", "$reverseArray"):
        yield name, "scalar", "$x", "$s", "array.type"
    for name, options in (("$map", {"in": "$$this"}), ("$filter", {"cond": True}),
                          ("$reduce", {"initialValue": 0, "in": "$$this"}), ("$sortArray", {"sortBy": -1})):
        yield name, "scalar", {"input": "$x", **options}, {"input": "$s", **options}, "array.type"
    match = {"input": "$x", "cond": True}
    yield "$filter", "limit", {**match, "limit": 1}, {**match, "limit": 0}, "array.filter_limit"
    zipped = {"inputs": ["$x", "$y"]}
    yield "$zip", "scalar", zipped, {"inputs": ["$x", "$s"]}, "array.type"
    longest = {**zipped, "useLongestLength": True, "defaults": [0, 1]}
    yield "$zip", "length", longest, {**longest, "defaults": [0]}, "array.zip_defaults"
    yield "$zip", "mode", longest, {**longest, "useLongestLength": False}, "array.zip_defaults"
    yield "$slice", "count", ["$x", 1, 1], ["$x", 1, -1], "array.slice_count"
    yield "$range", "step", [0, 3, 1], [0, 3, 0], "array.stride"
    yield "$indexOfArray", "scalar", ["$x", 1], ["$s", 1], "array.type"
    yield "$indexOfArray", "start", ["$x", 1, 0], ["$x", 1, -1], "array.index_bounds"
    yield "$indexOfArray", "end", ["$x", 1, 0, 2], ["$x", 1, 0, -1], "array.index_bounds"
    yield "$in", "scalar", [1, "$x"], [1, "$s"], "array.membership"
    for name in ("$setField", "$unsetField"):
        spec = {"field": "k", "input": "$obj"}
        if name == "$setField":
            spec["value"] = 1
        yield name, "scalar", spec, {**spec, "input": "$s"}, "object.input"


def text():
    for name in ("$indexOfBytes", "$indexOfCP"):
        yield name, "input", ["$s", "A"], ["$a", "A"], "text.search_type"
        yield name, "pattern", ["$s", "A"], ["$s", "$a"], "text.search_type"
        for label, token in (("null_needle", None), ("absent_needle", "$missing")):
            yield name, label, ["$s", "A"], ["$s", token], "text.search_type"
        error = "text.negative_error" if name == "$indexOfBytes" else "text.search_bounds"
        yield name, "negative", ["$s", "A", 0], ["$s", "A", -1], error
        yield name, "negative_end", ["$s", "A", 0, 2], ["$s", "A", 0, -1], error
        for label, value in (("text", "1"), ("fraction", 1.5)):
            yield name, label + "_start", ["$s", "A", 0], ["$s", "A", value], "text.search_offset"
            yield name, label + "_end", ["$s", "A", 0, 2], ["$s", "A", 0, value], "text.search_offset"
    for name in ("$strLenBytes", "$strLenCP"):
        for label, missing in (("missing", "$absent"), ("null", None)):
            yield name, label, "$s", missing, "text.length"
    yield "$bsonSize", "scalar", "$obj", "$s", "text.document"
    yield "$binarySize", "number", "$s", "$a", "text.binary"
    for name in ("$substr", "$substrBytes", "$substrCP"):
        reason = "text.cp_bounds" if name == "$substrCP" else "text.invalid_start"
        yield name, "start", ["$s", 0, 1], ["$s", -1, 1], reason
    yield "$substrCP", "count", ["$s", 0, 1], ["$s", 0, -1], "text.cp_bounds"
    for name in ("$ltrim", "$rtrim", "$trim"):
        yield (name, "limit", {"input": "$s", "chars": "A" * 4096},
               {"input": "$s", "chars": "A" * 4097}, "text.trim_length")
    for name in ("$regexFind", "$regexFindAll", "$regexMatch"):
        regex = {"input": "$s", "regex": Regex("a", "i")}
        yield name, "options", regex, {**regex, "options": "m"}, "regex.conflict"
    for name in ("$replaceOne", "$replaceAll"):
        sub = {"input": "$s", "find": "A", "replacement": "x"}
        yield name, "type", sub, {**sub, "find": "$a"}, "text.replace_type"
        yield name, "object", sub, ["$s", "A", "x"], "text.replace_shape"
        yield name, "unknown", sub, {**sub, "other": "x"}, "text.replace_shape"
        for key in sub:
            yield name, "absent_" + key, sub, {k: v for k, v in sub.items() if k != key}, "text.replace_shape"
            for label, invalid in (("int", "$a"), ("object", "$obj"), ("array", "$x"), ("double", 2.5)):
                if key != "find" or label != "int":
                    yield name, label + "_" + key, sub, {**sub, key: invalid}, "text.replace_type"
            for label, blank in (("missing", "$missing"), ("null", None)):
                inputs = dict.fromkeys(sub, blank)
                inputs[key] = "$obj"
                yield name, label + "_with_" + key, sub, inputs, "text.replace_type"
        for label, args in (("bad_pair", ["abc", "$x", 1.5]), ("bad_three", ["$obj", "$x", 1.5])):
            yield name, label, sub, dict(zip(sub, args, strict=True)), "text.replace_type"
    for label, args, reason in (("text", ["$a", "b"], "text.split_type"),
                                ("delimiter", ["$s", "$a"], "text.split_type"),
                                ("empty", ["$s", ""], "text.split_empty")):
        yield "$split", label, ["$s", "b"], args, reason


def input_errors():
    good = {"dateString": "2017-07-04", "format": "%Y-%m-%d"}
    yield "object", good, "2017-07-04", "date.object"
    yield "unknown", good, {**good, "extra": 1}, "date.unknown"
    yield "value_type", good, {**good, "dateString": 5}, "date.input_type"
    yield "format_type", good, {**good, "format": 5}, "date.layout_type"
    yield "format_object", good, {**good, "format": {}}, "date.layout_type"
    yield "invalid_code", good, {**good, "format": "%n", "onError": 1}, "date.invalid_code"
    yield "trailing_percent", good, {**good, "format": "%Y-%m-%d%"}, "date.unterminated"

    def trial(label, control, bad, fmt, rule="date.layout_error"):
        return label, {"dateString": control, "format": fmt}, {"dateString": bad, "format": fmt}, rule

    yield "empty_format", good, {**good, "format": ""}, "date.layout_error"
    yield trial("digits_year", "0201-07-04", "201-07-04", "%Y-%m-%d")
    yield "year_only", good, {"dateString": "201", "format": "%Y"}, "date.layout_error"
    yield "year_letter", good, {"dateString": "20i7", "format": "%Y"}, "date.layout_error"
    yield trial("trailing", "2017-07-04", "2017-07-04 extra", "%Y-%m-%d")
    yield trial("missing", "2017-07-04", "2017-07", "%Y-%m-%d")
    yield trial("null_byte", "12/31/2018", "12/31\0/2018", "%m/%d/%Y")
    yield "format_null_byte", good, {**good, "format": "%Y-%m\0-%d"}, "date.layout_error"
    yield trial("short_month", "Dec 31 2018", "Dece 31 2018", "%b %d %Y")
    yield trial("millisecond", "2017-01-01T00:00:00.3", "2017-01-01T00:00:00.i", "%Y-%m-%dT%H:%M:%S.%L")
    yield trial("iso_week", "2017-53", "2017-55", "%G-%V", "date.iso_error")
    yield trial("iso_day", "2017-7", "2017-8", "%G-%u", "date.iso_error")
    yield trial("iso_zero", "2017-1", "2017-0", "%G-%u", "date.iso_error")
    yield trial("iso_width", "2017-1", "2017-11", "%G-%u")
    yield trial("minutes_sign", "2017 +500", "2017 500", "%G %Z", "date.offset_error")
    yield "mixed_calendar", good, {"dateString": "12/31/2018", "format": "%m/%d/%G"}, "date.iso_error"
    yield "no_year", good, {"dateString": "ISO Week 52", "format": "ISO Week %V"}, "date.iso_error"
    base = {"dateString": "4/26/1992:+0445", "format": "%m/%d/%Y:%z"}
    yield "explicit_zone", base, {**base, "timezone": "+0500"}, "date.zone_conflict"
    yield "text_zone", good, {"dateString": "2017-07-12T22:23:55 Europe/Amsterdam"}, "date.zone_in_text"


def dates():
    for name in sorted(DATES | ISO | TIME):
        yield name, "string", "$when", "2018-03-20", "calendar.string"
    for name in ("$tsSecond", "$tsIncrement"):
        yield name, "date", "$stamp", "$when", "calendar.timestamp_error"
    for name in ("$dateAdd", "$dateSubtract"):
        d = {"startDate": "$when", "unit": "day", "amount": 1}
        yield name, "amount", d, {**d, "amount": 1.5}, "date.amount"
    for label, year in (("below", 0), ("above", 10000)):
        yield "$dateFromParts", label, {"year": 1970}, {"year": year}, "date.year"
    parsed = {"dateString": "2017-02-08T12:10:40.787Z"}
    for label, zone in (("zone", "UTC"), ("zero", "+00:00"), ("offset", "-05"), ("named", "Europe/Amsterdam")):
        yield "$dateFromString", label, parsed, {**parsed, "timezone": zone}, "date.double_zone"
    for label, valid, invalid, rule in input_errors():
        yield "$dateFromString", label, valid, invalid, rule
    direct = {"date": "$when", "unit": "month", "binSize": 1}
    for label, count in (("zero", 0), ("negative", -1)):
        yield "$dateTrunc", label, direct, {**direct, "binSize": count}, "date.size"


def conversions():
    for name in ("$toInt", "$toLong", "$toDecimal", "$toDouble"):
        yield name, "hex", "42", "0x6400", "convert.error"
    for name, valid, bad in (("int", "42", "-5.0"), ("long", "42", "1.5"), ("date", "2018-03-20", "Friday")):
        cast = {"to": name, "input": valid}
        yield "$convert", name, cast, {**cast, "input": bad}, "convert.error"
    yield "$toDate", "text", "2018-03-20", "Friday", "convert.error"
    for label, bad in (("short", "a" * 23), ("long", "0" * 25), ("digit", "0" * 23 + "x")):
        yield "$toObjectId", label, "0" * 24, bad, "convert.error"
    uuid = "867dee52-c331-484e-92d1-c56479b8e67e"
    for label, bad in (("short", uuid[:-1]), ("digit", "x" + uuid[1:])):
        yield "$toUUID", label, uuid, bad, "convert.error"


def branches():
    args = ["$a", 1, 0]
    for label, values in (("short", args[:-1]), ("empty", [])):
        yield "$cond", label, args, values, "limits.conditional", ARGS
    full = {"if": "$a", "then": 1, "else": 0}
    for field, code in (("if", 17080), ("then", 17081), ("else", 17082)):
        yield "$cond", field, full, {k: v for k, v in full.items() if k != field}, "limits.conditional", code
    yield "$cond", "extra", full, {**full, "i": "$a"}, "limits.conditional", 17083
    js = {"body": SCALE, "args": ["$a", "$b"], "lang": "js"}
    for label, value in (("body", 2), ("lang", "other"), ("args", 2)):
        yield "$function", label, js, {**js, label: value}, "script.function_shape", None


def metadata(*, driver):
    # The predicate cannot use an index. The indexKey projection drops
    # the unavailable field. Asking for textScore requires a text query.
    target = Subject("expression", "$meta", "text")
    m = population(target, [ROW], driver=driver)

    def request(which):
        stages = [{"$match": {"a": {"$gt": 1}}},
                  {"$project": {"_id": 0, "a": 1, "result": {"$meta": which}}}]
        return {"aggregate": m.collection, "pipeline": stages, "cursor": {}, "$db": m.database}

    m.steps.append(Step((*WIRE, "limits.metadata"), request("indexKey"),
                        cursor([{"a": 2}], m.database + "." + m.collection)))
    return reject(m, target, request("textScore"), ("fulltext.metadata",), None)


def cases(*, driver):
    yield from binary_trials(driver=driver)
    yield from finite_trials(driver=driver)
    yield from nonfinite_trials(driver=driver)
    row = {**ROW, "stamp": Timestamp(2 << 32 | 3)}
    for family in (numbers, arrays, text, dates, conversions):
        for name, label, valid, invalid, rule in family():
            target = Subject("expression", name, label)
            trial = calculated(target, [row], project(result={name: valid}), project(result={name: invalid}),
                               rule, driver=driver)
            yield date_readings.paired(trial)
    for name, label, valid, invalid, rule, code in branches():
        target = Subject("expression", name, label)
        yield aggregate(target, [ROW], project(result={name: valid}), project(result={name: invalid}),
                        rule, code, driver=driver)
    for label, good, bad in (("below", 0.0, -0.1), ("above", 1.0, 1.5)):
        target = Subject("expression", "$sampleRate", label)
        yield calculated(target, [ROW], [rate(good)], [rate(bad)], "sample.invalid_rate", driver=driver)
    yield metadata(driver=driver)
