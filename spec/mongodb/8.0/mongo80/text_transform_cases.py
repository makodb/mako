"""Literal transformations in projections, writes and client cursors."""

from dataclasses import replace
from itertools import product

from .aggregate_cases import published, run
from .array_cases import project
from .client import Client, ComparedCall
from .collation_cases import base, french
from .histories import read_all
from .model import Model
from .terms import Undefined, fail
from .text_transform import WHITESPACE


def ascii_words():
    return [{"_id": i, "v": value, "w": other} for i, (value, other) in enumerate(
        (("Ab", "ab"), ("Zoo", "apple"), ("", "a"), ("B", "bee"), ("AA", "a")), 1)]


def case():
    return project(order={"$strcasecmp": ["$v", "$w"]}, lower={"$toLower": "$v"},
                   upper={"$toUpper": "$w"}, label={"$concat": ["$v", "/", "$w"]},
                   both={"$toUpper": {"$concat": ["$v", "-", "$w", " 123"]}})


def tokens():
    return [{"_id": i, "v": value, "sep": delim} for i, (value, delim) in enumerate(
        (("🚀a🚀b🚀", "🚀"), ("aa--bb----c", "--"), ("abc", "xy"), ("", "!"), ("a\0b", "\0")), 1)]


def parts():
    return project(parts={"$split": ["$v", "$sep"]},
                   pair={"$split": [{"$concat": ["$v", "|", "$sep"]}, "|"]})


def edges(**options):
    return project(**{op: {"$" + op: {"input": "$v", **options}} for op in ("ltrim", "rtrim", "trim")})


def patterns():
    return [{"_id": i, "v": text}
            for i, text in enumerate(("cafe", "Cafe", "café", "cafe\u0301", "caféCafecafécafé"), 1)]


def substitutions(**changes):
    arg = {"input": "$v", "find": "café", "replacement": "☕", **changes}
    return project(first={"$replaceOne": arg}, every={"$replaceAll": arg})


def trim_probe(op="$trim", width=4098):
    name = "trim_units" if (op, width) == ("$trim", 4098) else f"units_{op[1:]}_{width}"
    chars = "é" * (width // 2) + "x" * (width % 2)
    h = run(name, [{"_id": 1, "v": "éaé", "chars": chars}],
            [project(result={op: {"input": "$v", "chars": "$chars"}})])
    if width == 4096:
        return h
    chars_result = {"$trim": "a", "$ltrim": "aé", "$rtrim": "éa"}[op]
    return published(h, "text.trim_characters", [{"_id": 1, "result": chars_result}])


def replacement_cases():
    omitted = object()
    values = ("text", "needle", "value")
    combinations = product(*[(term, None, Undefined(), omitted) for term in ("abb", "b", "x")])
    pipeline = substitutions(input="$text", find="$needle", replacement="$value")
    nulls = [{"_id": i, **{k: v for k, v in zip(values, operands, strict=True) if v is not omitted}}
             for i, operands in enumerate(combinations, 1)]
    yield "replacement_fields", nulls, pipeline
    for label, examples in (
            ("empty_find", (("", "", "abc"), ("..", "", "abc"), ("a\0b", "", "é"), ("abc", "", ""),
                            ("", "", ""), ("aaa", "", "a"))),
            ("overlap", (("aaaaa", "aa", "a"), ("abababa", "aba", "X"), ("a.b.c", ".", ".."),
                         ("∫∫a∫", "∫", "∫𝄞"), ("ab\0ab", "\0", "Z"), ("", "x", "z")))):
        rows = [{"_id": n, "text": text, "needle": find, "value": value}
                for n, (text, find, value) in enumerate(examples, 1)]
        yield "replacement_" + label, rows, pipeline


def boundaries():
    # A unique final ASCII marker makes its byte index observable. Never
    # return intermediate text or rely on decoding bytes inside a character.
    samples = (("abZ", "!"), ("éZ", "!"), ("e\u0301Z", "!"), ("中Z", "xy"), ("🚀Z", "é"),
               ("é\0中🚀Z", "/"), ("éZ", ""), ("éZ", "\0"))
    rows = [{"_id": n, "text": text, "value": replacement}
            for n, (text, replacement) in enumerate(samples, 1)]
    expr = {"$replaceAll": {"input": "$text", "find": "", "replacement": "$value"}}
    pipeline = project(length={"$strLenBytes": expr}, size={"$binarySize": expr},
                       marker={"$indexOfBytes": [expr, "Z"]})
    by_byte = []
    for row in rows:
        length = len(row["text"].encode("utf-8"))
        width = len(row["value"].encode("utf-8"))
        size = length + (length + 1) * width
        by_byte.append({"_id": row["_id"], "length": size, "size": size, "marker": length - 1 + length * width})
    return rows, pipeline, by_byte


def boundary_raw():
    rows, pipeline, by_byte = boundaries()
    return published(run("replacement_unicode", rows, [pipeline]), "text.replace_octets", by_byte)


def boundary_client():
    rows, pipeline, by_byte = boundaries()
    c = Client("replacement_unicode")
    c.insert(rows, many=True)
    c.aggregate(pipeline)
    call = c.calls[-1]
    anchored = replace(call, rules=(*call.rules, "client.replace_unicode"))
    alternate = replace(call.expect, fields={**call.expect.fields, "rows": by_byte})
    c.calls[-1] = ComparedCall.alongside(anchored, "client.replace_octets", alternate)
    c.find({}, sort={"_id": 1})
    return c.finish()


def histories():
    yield boundary_raw()
    for name, rows, pipeline in replacement_cases():
        yield run(name, rows, [pipeline])
    yield run("case", ascii_words(), [case()])
    yield run("tokens", tokens(), [parts()])
    yield run("no_text", [{"_id": 1, "v": None}], [
        project(lower={"$toLower": "$v"}, upper={"$toUpper": "$v"},
                joined={"$concat": ["b", "$v"]}, missing={"$concat": ["$missing", "end"]}),
        edges()])
    yield run("default_edges", [{"_id": i, "v": c + "a" + c + "b" + c}
                                for i, c in enumerate(WHITESPACE, 1)], [edges()])
    yield run("other_edges", [{"_id": 1, "v": "\u2028a\u2029"}, {"_id": 2, "v": "\u3000 b\u205f"}],
              [edges()])
    yield run("custom_edges", [{"_id": i, "v": s, "extra": "é🚀 "}
                               for i, s in enumerate(("🚀 ée\u0301 🚀", "ébé", "  ", "", "\t a\t"), 1)],
              [edges(chars="$extra"), edges(chars=""), edges(chars="é🚀")])
    for size in (4096, 4097):
        for op in ("$ltrim", "$rtrim", "$trim"):
            yield run(f"chars_{op[1:]}_{size}", [{"_id": 1, "v": "xax", "chars": "x" * size}],
                      [project(result={op: {"input": "$v", "chars": "$chars"}})])
    for op in ("$trim", "$ltrim", "$rtrim"):
        for width in (4096, 4097, 4098):
            yield trim_probe(op, width)
    for i, args in enumerate((["$n", "."], ["word", "$n"], ["$nil", "."], ["word", "$nil"],
                              ["$missing", "."], ["word", "$missing"], ["word", ""])):
        h = run(f"bad_split_{i}", [{"_id": 1, "n": 7, "nil": None}], [project(bad={"$split": args})])
        yield published(h, "text.split_null", fail()) if i in (2, 3) else h
    m = base("literal_replace", french(), patterns())
    for pipeline in (substitutions(), substitutions(find="Cafe"), substitutions(find="cafe\u0301", replacement="")):
        m.issue({"aggregate": m.collection, "pipeline": pipeline, "cursor": {}})
    read_all(m)
    yield m.finish()
    args = [{"input": "$absent"}, {"find": "$absent"}]
    keys = ("input", "find", "replacement")
    yield run("null_replace", [{"_id": 1, "v": "café", "n": None}],
              [substitutions(**opts) for opts in args + [{k: "$n"} for k in keys]])
    arg = {"input": "blue", "find": "b", "replacement": "B"}
    for op in ("$replaceOne", "$replaceAll"):
        yield run("numeric_" + op[1:], [{"_id": 1, "n": 2}],
                  [project(bad={op: {**arg, key: "$n"}}) for key in keys])
    m = Model("transform-write", "tags")
    m.issue({"insert": m.collection, "documents": [{"_id": 1, "v": "  p:q  "}, {"_id": 2, "v": "r:s:t\n"}]})
    label = {"$replaceAll": {"input": {"$trim": {"input": "$v"}}, "find": ":", "replacement": "-"}}
    stages = [{"$set": {"tag": {"$concat": ["id/", {"$toUpper": label}]}}}]
    m.issue({"update": m.collection, "updates": [{"q": {}, "u": stages, "multi": True}]})
    read_all(m)
    yield m.finish()


def clients():
    yield boundary_client()
    for name, rows, pipeline in replacement_cases():
        client = Client(name)
        client.insert(rows, many=True)
        client.aggregate(pipeline, batchSize=5)
        client.find({}, sort={"_id": 1})
        yield client.finish()
    for name, rows, pipeline in (("ascii", ascii_words(), case()), ("tokens", tokens(), parts())):
        c = Client("transform_" + name)
        c.insert(rows, many=True)
        c.aggregate(pipeline, batchSize=2)
        yield c.finish()
    c = Client("literal_replace")
    c.insert(patterns(), many=True)
    c.aggregate(substitutions(), wrapped=True, collation=french(), batchSize=3)
    c.aggregate(edges(chars="café"), batchSize=2)
    yield c.finish()
