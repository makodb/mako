"""Text indexing, extraction and byte counts in the wire and C profiles."""

from dataclasses import replace

from .aggregate_cases import run
from .array_cases import project
from .client import Client
from .terms import Binary, Contains, Long, Millis, ObjectId, OneOf, SourceReview, fail, ok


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
    disputed = replace(attempt, review=SourceReview("text.negative_error", fail()),
                       expect=OneOf((attempt.expect, alternate)))
    return replace(h, steps=(setup, disputed, read))


def histories():
    yield run("unicode", samples(), [lengths(), slices(), locate()])
    yield run("size", sizes(), [measure()])
    strings = [{"_id": 1}, {"_id": 2, "v": None}, {"_id": 3, "v": ""}]
    yield run("nullable_text", strings, [project(
        byte={"$substrBytes": ["$v", 0, 3]}, cp={"$substrCP": ["$v", 0, 3]},
        offset={"$indexOfBytes": ["$v", "a"]}, char={"$indexOfCP": ["$v", "a"]})])
    yield run("ascii_legacy", [{"_id": 1, "v": "parts-18"}], [project(
        part={"$substr": ["$v", 1, 4]}, tail={"$substr": ["$v", 3, -1]},
        same={"$substrBytes": ["$v", 1, 4]})])
    yield run("ascii_negative_start", [{"_id": 1, "v": "parts-18"}],
              [project(none={"$substr": ["$v", -1, 2]})])
    for i, op in enumerate(("$strLenBytes", "$strLenCP")):
        for j, row in enumerate(strings[:2]):
            yield run(f"length_missing_{i}_{j}", [row], [project(x={op: "$v"})])
    yield run("size_bad", [{"_id": 1, "v": 67}],
              [project(x={op: "$v"}) for op in ("$bsonSize", "$binarySize")])
    yield run("slice_boundaries", [{"_id": 1, "v": "a🚀z"}], [
        project(x={"$substrBytes": ["$v", start, count]})
        for start, count in ((2, 3), (0, 2), (3, 1), (4, 1), (1, 4))])
    for op in ("$substrBytes", "$substrCP"):
        yield run("invalid_" + op[1:], [{"_id": 1, "v": 12}], [project(x={op: ["$v", 0, 1]})])
        yield run("invalid_structured_" + op[1:], [{"_id": 1, "v": [], "w": {"x": 1}}],
                  [project(x={op: [path, 0, 1]}) for path in ("$v", "$w")])
    for op in ("$indexOfBytes", "$indexOfCP"):
        bad = [["$v", None], ["$v", 12], [20, "x"], ["$v", "e", 0, -2]]
        if op == "$indexOfCP":
            bad.append(["$v", "n", -1])
        yield run("invalid_" + op[1:], [{"_id": 1, "v": "one"}], [project(x={op: args}) for args in bad])
    yield dispute()


def clients():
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
