"""Text indexing, extraction and byte counts in the wire and C profiles."""

from dataclasses import replace

from .aggregate_cases import compare_aggregate, published, run
from .array_cases import project
from .client import Client
from .terms import Binary, Contains, Long, Millis, ObjectId, SourceReview, Undefined, fail, ok


def samples():
    values = ["aé界🚀zé", "a界é🚀z界", "a🚀界éz🚀", "ae\u0301界ze", "a\u0000b\u0000za"]
    return [{"_id": i, "v": text, "token": text[1], "width": len(text[1].encode("utf-8"))}
            for i, text in enumerate(values, 1)]


def lengths():
    return project(octets={"$strLenBytes": "$v"}, points={"$strLenCP": "$v"},
                   binary={"$binarySize": "$v"}, encoded={"$bsonSize": "$$ROOT"})


def slices():
    return project(second={"$substrCP": ["$v", 1, 1]},
                   equivalent={"$substrBytes": ["$v", 1, "$width"]},
                   tail={"$substrCP": ["$v", 2, 10]},
                   first={"$substrBytes": ["$v", 0, 1]},
                   empty={"$substrBytes": ["$v", 1, 0]},
                   beyond={"$substrCP": ["$v", 20, 0]},
                   all={"$substrBytes": ["$v", 0, {"$strLenBytes": "$v"}]})


def locate():
    return project(byte={"$indexOfBytes": ["$v", "z"]},
                   point={"$indexOfCP": ["$v", "z"]},
                   repeatedByte={"$indexOfBytes": ["$v", "$token", {"$add": [1, "$width"]}]},
                   repeatedPoint={"$indexOfCP": ["$v", "$token", 2]},
                   first={"$indexOfCP": ["$v", "$token", 0, 3]},
                   none={"$indexOfBytes": ["$v", "z", 0, 1]},
                   reversed={"$indexOfCP": ["$v", "$token", 4, 2]},
                   past={"$indexOfBytes": ["$v", "$token", 90]},
                   missing={"$indexOfCP": ["$v", "missing"]})


def sizes():
    return [{"_id": 1, "obj": {}, "payload": Binary(b"")},
            {"_id": 2, "obj": None, "payload": None},
            {"_id": 3, "obj": {"k": "café", "list": [None, True, 5, Long(5), {"z": -4.5}]},
             "payload": Binary(b"\x00\xfe\xff\x03")},
            {"_id": 4, "obj": {"a": list(range(12)), "b": [[], {"中": 1}]}, "payload": "e\u0301"},
            {"_id": 5, "obj": {"time": Millis(123), "id": ObjectId(bytes(range(12)))}, "payload": "界🚀"}]


def measure():
    return project(encoded={"$bsonSize": "$$ROOT"}, nested={"$bsonSize": "$obj"},
                   content={"$binarySize": "$payload"})


def dispute():
    sample = {"$indexOfBytes": ["vanilla", "ll", -1]}
    h = run("negative_byte_start", [{"_id": 1}], [project(result=sample)])
    setup, attempt, read = h.steps
    alternate = ok(cursor=Contains({"id": Long(0), "ns": read.expect.fields["cursor"].fields["ns"],
                                    "firstBatch": [{"_id": 1, "result": -1}]}))
    disputed = replace(attempt, review=SourceReview("text.negative_example", alternate), expect=fail(40097))
    return replace(h, steps=(setup, disputed, read))


def search_cases():
    nulls = [{"_id": 1}, {"_id": 2, "v": None}, {"_id": 3, "v": Undefined()}]
    for op in ("$indexOfBytes", "$indexOfCP"):
        yield op[1:] + "_null", nulls, project(
            ordinary={op: ["$v", "a"]}, absent={op: ["$v", "$missing"]}, wrong={op: ["$v", 4]},
            explicit={op: ["$v", None]})
        rows = []
        for i, text in enumerate(("", "abc", "∫x", "a🚀b", "a\0b"), 1):
            size = len(text.encode()) if op == "$indexOfBytes" else len(text)
            rows.append({"_id": i, "v": text, "needle": "", "size": size})
        yield op[1:] + "_empty", rows, project(
            first={op: ["$v", "$needle"]}, after={op: ["$v", "$needle", 12]},
            reversed={op: ["$v", "", 3, 1]}, inside={op: ["$v", "$needle", 1]})
        yield op[1:] + "_end", rows, project(
            atEnd={op: ["$v", "$needle", "$size"]}, beyond={op: ["$v", "", 99, 99]})
        yield op[1:] + "_equal", rows, project(equal={op: ["$v", "", 1, 1]})
        yield op[1:] + "_zero", rows, project(zero={op: ["$v", "$needle", 0, 0]})
        yield op[1:] + "_offsets", rows, project(
            first={op: ["$v", "b", 0.0, Long(8)]}, zero={op: ["$v", "\0", 0, "$size"]},
            after={op: ["$v", "x", Long(1), 4.0]})


    # The release examples relate a bounded search to an unbounded
    # search on a slice. Keep that second operation independently checkable.
    controls = [{"_id": i, "v": v, "start": start, "end": end}
                for i, (v, start, end) in enumerate((
                    ("", 0, 0), ("a", 0, 0), ("∫x", 1, 1), ("a🚀b", 3, 3),
                    ("a\0b", 1, 2), ("e\u0301", 1, 8), ("🚀", 1, 4)), 1)]
    cut = {"$substrCP": ["$v", "$start", {"$subtract": ["$end", "$start"]}]}
    yield "cp_slice_equivalence", controls, project(
        slice=cut, relative={"$indexOfCP": [cut, ""]},
        absolute={"$add": ["$start", {"$indexOfCP": [cut, ""]}]})


ENDPOINTS = ("indexOfCP_end", "indexOfCP_equal", "indexOfCP_zero")


def positions(name, rows):
    """Search starts on a code point, with the empty input identity."""
    def locate(text, start, end):
        if not text and start == 0:
            return 0
        return start if start < min(end, len(text)) else -1

    result = []
    for row in rows:
        text = row["v"]
        bounds = {
            "indexOfCP_end": {"atEnd": (len(text), len(text)), "beyond": (99, 99)},
            "indexOfCP_equal": {"equal": (1, 1)},
            "indexOfCP_zero": {"zero": (0, 0)},
        }
        offsets = {k: locate(text, *pair) for k, pair in bounds[name].items()}
        result.append({"_id": row["_id"], **offsets})
    return result


def search_wire(name, rows, pipeline):
    h = run(name, rows, [pipeline])
    if name in ENDPOINTS:
        return published(h, "text.search_positions", positions(name, rows))
    return h


def histories():
    for name, rows, pipeline in search_cases():
        yield search_wire(name, rows, pipeline)
    yield run("unicode", samples(), [lengths(), slices(), locate()])
    yield run("size", sizes(), [measure()])
    strings = [{"_id": 1}, {"_id": 2, "v": None}, {"_id": 3, "v": ""}]
    yield run("nullable_text", strings, [project(
        byte={"$substrBytes": ["$v", 0, 3]}, cp={"$substrCP": ["$v", 0, 3]},
        offset={"$indexOfBytes": ["$v", "a"]}, char={"$indexOfCP": ["$v", "a"]})])
    yield run("ascii_legacy", [{"_id": 1, "v": "parts-18"}], [project(
        part={"$substr": ["$v", 1, 4]}, tail={"$substr": ["$v", 3, -1]},
        same={"$substrBytes": ["$v", 1, 4]})])
    legacy = run("ascii_negative_start", [{"_id": 1, "v": "parts-18"}],
                 [project(none={"$substr": ["$v", -1, 2]})])
    yield published(legacy, "text.legacy_start", [{"_id": 1, "none": ""}])
    yield run("byte_positions", [{"_id": 1, "v": "abcd"}], [
        project(negative={"$substrBytes": ["$v", -1, 0]}),
        project(part={"$substrBytes": ["$v", 1.9, 2.9]}, tail={"$substrBytes": ["$v", 2, -5]},
                empty={"$substrBytes": ["$v", Long(10), -1]})])
    yield run("cp_positions", [{"_id": 1, "v": "abc"}], [project(part={"$substrCP": ["$v", i, n]})
                for i, n in (("a", 1), (0, "b"), (2.2, 2), (0, 1.1), (-1, 3), (1, -3), (1.0, Long(2)))])
    for i, op in enumerate(("$strLenBytes", "$strLenCP")):
        for j, row in enumerate(strings[:2]):
            yield run(f"length_missing_{i}_{j}", [row], [project(x={op: "$v"})])
    yield run("size_bad", [{"_id": 1, "v": 67}],
              [project(x={op: "$v"}) for op in ("$bsonSize", "$binarySize")])
    yield run("slice_boundaries", [{"_id": 1, "v": "a🚀z"}], [
        project(x={"$substrBytes": ["$v", start, count]})
        for start, count in ((2, 3), (0, 2), (3, 1), (4, 1), (1, 4))])
    for op in ("$substrBytes", "$substrCP"):
        numeric = run("invalid_" + op[1:], [{"_id": 1, "v": 12}], [project(x={op: ["$v", 0, 1]})])
        yield published(numeric, "text.substring_type", fail())
        cast = run("coerce_" + op[1:], [{"_id": i, "v": value}
                   for i, value in enumerate((123, Long(-12345), Millis(0)), 1)],
                   [project(x={op: ["$v", 1, 1]}, all={op: ["$v", 0, 1000]})])
        yield published(cast, "text.substring_type", fail())
        yield run("invalid_structured_" + op[1:], [{"_id": 1, "v": [], "w": {"x": 1}}],
                  [project(x={op: [path, 0, 1]}) for path in ("$v", "$w")])
    for op in ("$indexOfBytes", "$indexOfCP"):
        bad = [["$v", None], ["$v", 12], [20, "x"], ["$v", "e", 0, -2]]
        bad.append(["$v", "n", -1])
        yield run("invalid_" + op[1:], [{"_id": 1, "v": "one"}], [project(x={op: args}) for args in bad])
    yield dispute()


def clients():
    for name, rows, pipeline in search_cases():
        client = Client(name)
        client.insert(rows, many=True)
        client.aggregate(pipeline, batchSize=2)
        if name in ENDPOINTS:
            compare_aggregate(client, positions(name, rows), "client.search_empty", "client.search_positions")
        client.find({}, sort={"_id": 1})
        yield client.finish()
    c = Client("unicode")
    c.insert(samples(), many=True)
    c.aggregate(lengths(), batchSize=2)
    c.aggregate(slices(), wrapped=True)
    c.aggregate(locate(), batchSize=3)
    c.find({}, sort={"_id": 1})
    yield c.finish()
    c = Client("content_sizes")
    c.insert(sizes(), many=True)
    c.aggregate(measure(), batchSize=2)
    yield c.finish()
