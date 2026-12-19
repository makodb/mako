"""Argument diagnostics and value failures for conversion expressions."""
from bson import Binary, Decimal128, Int64

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline


def convert(expression, value=1, batch=1):
    return aggregate([{"$documents": [{"v": {"$literal": value}}]}, {"$project": {"out": expression}}], batch, 1)


def cases():
    for i, fields in enumerate([None, True, "x", 1, [], [1, 2], {}, {"from": 1}, {"input": 1}, {"to": "int"},
                               {"input": 1, "to": "long", "byteOrder": "little"}]):
        yield f"parse-{i}", convert({"$convert": fields}), []
    for op in ("$toBool", "$toInt", "$toLong", "$toDouble", "$toDecimal", "$toString", "$toDate",
               "$toObjectId", "$toUUID"):
        for i, args in enumerate([[], [1, 2], [1, 2, 3]]):
            yield f"alias-{op}-{i}", convert({op: args}), []
    for i, target in enumerate([
        "integer", "foo", -3, 23, 128, 255, Int64(2**33), -1.5, True, [], {}, {"value": 2},
        {"type": False}, {"type": "badName"}, {"type": 3.5}, {"type": 30}, Decimal128("2.5"),
    ]):
        for j, expr in enumerate([target, "$v"]):
            yield f"target-{i}-{j}", convert({"$convert": {"input": 1, "to": expr}}, target), []
    for i, fmt in enumerate([1, False, {}, [], "raw", "base32", "unknown", "HEX", "uuid", "utf8"]):
        for j, value in enumerate([1, "test", Binary(b"ok")]):
            fields = {"input": "$v", "to": "binData" if j == 1 else "string", "format": fmt}
            yield f"format-{i}-{j}", convert({"$convert": fields}, value), []
    for i, subtype in enumerate([True, None, 1.25, "raw", [], {}, 2, 6, 7, 9, 10, 127, 128, 255, 256, -1]):
        target = {"type": "binData", "subtype": subtype}
        for j, src in enumerate(["6162", Binary(b"ab")]):
            result = {"$convert": {"input": "$v", "to": target, "format": "hex"}}
            # PyMongo 4.18 cannot re-encode a Binary with subtype 255.
            # Compare the bytes as hex and check the tag in the Node test.
            if subtype == 255:
                result = {"$convert": {"input": result, "to": "string", "format": "hex"}}
            yield f"binary-{i}-{j}", convert(result, src), []
    for op in ("$toInt", "$toLong", "$toDouble", "$toDecimal", "$toObjectId", "$toUUID"):
        for i, value in enumerate([
            "", "x", "1x", "-2.5", " ", " 1", "12 ", "1e", "+", "0x2f", "0X2f", "-0xFF", "0x",
            "9999999999999999999999999", "1e6500", "1e-6500", "NaN", "Infinity", "-Infinity", "a\x00b",
            "bad-object-id-of-24chars", "123456781234567812345678", "00000000-0000-0000-0000-000000000000",
        ]):
            yield f"text-{op}-{i}", convert({op: "$v"}, value, i % 3), []
    for op in ("$toInt", "$toLong", "$toDouble", "$toDate"):
        for i, value in enumerate([float("nan"), float("inf"), float("-inf"), Decimal128("NaN"),
                                   Decimal128("Infinity"), Decimal128("-Infinity"), Decimal128("1E+400"),
                                   1e30, -1e30, Decimal128("1E-500")]):
            yield f"range-{op}-{i}", convert({op: "$v"}, value), []
    for i, value in enumerate([Int64(2**42), Int64(-(2**42)), 2147483647.5, Decimal128("1E+13")]):
        yield f"int-overflow-{i}", convert({"$toInt": "$v"}, value), []

    for i, fields in enumerate([
        {"to": "binData"}, {"to": "binData", "format": "auto"},
        {"to": {"type": "binData", "subtype": 4}, "format": "hex"},
        *[{"to": {"type": "binData", "subtype": v}, "format": "hex"} for v in (3, 5)],
        *[{"to": "binData", "format": v} for v in ("hex", "base64", "base64url")],
    ]):
        for j, text in enumerate(["", "a", "ab", "zz", "abc3z0", "%%++", "YWJj", "a-_+", "a===", "test"]):
            yield f"decode-{i}-{j}", convert({"$convert": {"input": "$v", **fields}}, text), []
    for i, fmt in enumerate([None, "uuid", "auto", "utf8"]):
        fields = {"input": "$v", "to": "string", "format": fmt}
        yield f"encode-{i}", convert({"$convert": fields}, Binary(b"hi")), []
    for i, text in enumerate(["9223372036854775808", "-2147483649", "-9223372036854775809", "2147483648",
                              "9223372036854775807", "1.0", ".5", "0x1", ".a", "i", "n", "+infZ"]):
        for j, op in enumerate(["$toInt", "$toLong", "$toDouble", "$toDecimal"]):
            yield f"boundary-{i}-{j}", convert({op: "$v"}, text), []


def capture(address, client):
    return capture_pipeline(address, client, "conversion_errors_probe", [{"dropDatabase": 1}], cases())


def conversion_errors_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
