"""Extended JSON wrapper grammar and the conversion example, separate from the BSON corpus."""

from json import dumps

from . import bson_corpus
from .bson_time import PROFILE, call
from .client import ClientHistory
from .decimal128 import parse as decimal
from .terms import Binary, BsonLimit, Code, Kind, Long, Millis, ObjectId, Regex, Timestamp

SOURCE = "drivers/extended-json/extended-json.md"
UUID = "c8edabc3-f738-4ca3-b68d-ab92a91478a3"
OID = "57e193d7a9cc81b4027498b5"
REF = "57e193d7a9cc81b4027498b1"
LOCAL = "57fd71e96e32ab4225b723fb"
SCRIPT = "function() {}"
EPOCH = "1970-01-01T00:00:00Z"


def native(subtype):
    def oid(hexadecimal):
        return ObjectId(bytes.fromhex(hexadecimal))

    return {
        "_id": oid(OID), "String": "string", "Int32": 42, "Int64": Long(42),
        "Double": 42.42, "Decimal": decimal("1234.5"), "Binary": Binary(bytes.fromhex(UUID.replace("-", "")), 4),
        "BinaryUserDefined": Binary(b"123", subtype), "Code": Code(SCRIPT), "CodeWithScope": Code(SCRIPT, {}),
        "Subdocument": {"foo": "bar"}, "Array": list(range(1, 6)), "Timestamp": Timestamp(42 << 32 | 1),
        "RegularExpression": Regex("foo*", "ix"), "DatetimeEpoch": Millis(0),
        "DatetimePositive": Millis(253402300799999), "DatetimeNegative": Millis(-62135596800000),
        "True": True, "False": False,
        "DBRef": {"$ref": "collection", "$id": oid(REF), "$db": "database"},
        "DBRefNoDB": {"$ref": "collection", "$id": oid(LOCAL)},
        "Minkey": BsonLimit.MIN_KEY, "Maxkey": BsonLimit.MAX_KEY, "Null": None,
    }


def form(subtype, relaxed=False):
    def number(tag, value):
        return value if relaxed else {tag: str(value)}

    return {
        "_id": {"$oid": OID}, "String": "string", "Int32": number("$numberInt", 42),
        "Int64": number("$numberLong", 42), "Double": number("$numberDouble", 42.42),
        "Decimal": {"$numberDecimal": "1234.5"},
        "Binary": {"$binary": {"base64": "yO2rw/c4TKO2jauSqRR4ow==", "subType": "04"}},
        "BinaryUserDefined": {"$binary": {"base64": "MTIz", "subType": format(subtype, "02x")}},
        "Code": {"$code": SCRIPT}, "CodeWithScope": {"$code": SCRIPT, "$scope": {}},
        "Subdocument": {"foo": "bar"}, "Array": [number("$numberInt", n) for n in range(1, 6)],
        "Timestamp": {"$timestamp": {"t": 42, "i": 1}},
        "RegularExpression": {"$regularExpression": {"pattern": "foo*", "options": "ix"}},
        "DatetimeEpoch": {"$date": EPOCH if relaxed else {"$numberLong": "0"}},
        "DatetimePositive": {"$date": "9999-12-31T23:59:59.999Z" if relaxed else {"$numberLong": "253402300799999"}},
        "DatetimeNegative": {"$date": {"$numberLong": "-62135596800000"}},
        "True": True, "False": False,
        "DBRef": {"$ref": "collection", "$id": {"$oid": REF}, "$db": "database"},
        "DBRefNoDB": {"$ref": "collection", "$id": {"$oid": LOCAL}},
        "Minkey": {"$minKey": 1}, "Maxkey": {"$maxKey": 1}, "Null": None,
    }


def history(name, step):
    return ClientHistory("bson-ejson-" + name, (step,), profile=PROFILE)


def read(name, rule, value, data):
    text = value if type(value) is str else dumps(value, separators=(",", ":"))
    if data is None:
        expected = {"accepted": False, "message": Kind.NONEMPTY}
    else:
        expected = {"accepted": True, "document": data, "keys": list(data)}
    return history(name, call("init_from_json", "client.ejson_" + rule, expected, json=text, inspectDocument=True))


def write(name, rule, document, value, *, relaxed=False):
    api = "as_relaxed_extended_json" if relaxed else "as_canonical_extended_json"
    expected = {"json": bson_corpus.json_value(dumps(value)), "keys": list(value)}
    return history(name, call(api, "client.ejson_" + rule, expected, renderDocument=document))


def nested(depth):
    """A root document containing depth minus one subdocuments, with no scalar leaf."""
    raw = b"\x05\x00\x00\x00\x00"
    for _ in range(depth - 1):
        raw = (len(raw) + 8).to_bytes(4, "little") + b"\x03x\0" + raw + b"\0"
    return Binary(raw)


def reader_release():
    """Check distinct outcomes on identical JSON bytes and controls on nearby legal forms."""
    def rejected(label, rule, text, message, *, inspect=True):
        options = {"inspectDocument": True} if inspect else {}
        value = {"accepted": False, "message": message}
        return history(label + "_261", call("init_from_json", "client.ejson_" + rule,
                                            value, json=text, **options))

    yield rejected("type-int", "type_261", '{"zipCode":{"$type":2}}', 'Unexpected integer 2 in type "binary"')
    yield read("type-int-wrapper", "type_261", {"zipCode": {"$type": {"$numberInt": "2"}}},
               {"zipCode": {"$type": 2}})
    for n in (-2**63 - 1, 2**63):
        yield rejected("overflow" + str(n), "range_261", '{"v":' + str(n) + '}',
                       f'Number "{n}" is out of range')
        yield read("fraction" + str(n), "range_261", '{"v":' + str(n) + '.0}', {"v": float(n)})

    # A chain with 99 object frames may end in {}. Opening its next key needs frame 100.
    limit = 99
    for depth in (limit, 100, 200):
        prefix = '{"x":'
        text = prefix * (depth - 1) + '{}' + '}' * (depth - 1)
        label = "parse-depth-" + str(depth)
        if depth == limit:
            yield history(label, call("init_from_json", "client.ejson_depth_261",
                                      {"accepted": True, "document": nested(depth)}, json=text))
        else:
            position = (limit - 1) * len(prefix) + 1
            diagnostic = f'Got parse error at """, position {position}: "LEVELS_EXCEEDED"'
            yield rejected(label, "depth_261", text, diagnostic, inspect=False)


def histories():
    # The numeric Python subtype and the canonical example's quoted hexadecimal subtype differ.
    result = [read("printed", "printed", form(0x80), native(0x80)),
              write("canonical", "canonical", native(80), form(80)),
              write("relaxed", "relaxed", native(80), form(80, True), relaxed=True)]
    value = native(80)
    value["Int64"] = 42  # The relaxed example loses integer width.
    result.append(read("relaxed-input", "relaxed_input", form(80, True), value))
    for tag, subtype in (("decimal", 80), ("hexadecimal", 0x80)):
        result.append(write("subtype-" + tag, "subtype", {"b": Binary(b"123", subtype)},
                            {"b": form(subtype)["BinaryUserDefined"]}))
    for text, variant in ((UUID, "lower"), (UUID.upper(), "upper")):
        result.append(read("uuid-" + variant, "uuid", {"Binary": {"$uuid": text}},
                           {"Binary": native(80)["Binary"]}))
    result.extend((
        read("oid-upper", "hex", {"v": {"$oid": OID.upper()}}, {"v": native(80)["_id"]}),
        read("subtype-upper", "hex", {"v": {"$binary": {"subType": "AB", "base64": "eA=="}}},
             {"v": Binary(b"x", 0xab)}),
        read("scope-code", "order", {"v": {"$scope": {}, "$code": SCRIPT}}, {"v": Code(SCRIPT, {})}),
        read("code-scope", "order", {"v": {"$code": SCRIPT, "$scope": {}}}, {"v": Code(SCRIPT, {})}),
        read("timestamp", "order", {"v": {"$timestamp": {"i": 1, "t": 2}}}, {"v": Timestamp(2 << 32 | 1)}),
        read("regex", "order", {"v": {"$regularExpression": {"options": "ix", "pattern": "foo*"}}},
             {"v": Regex("foo*", "ix")}),
    ))
    for key, obj in (("ref", {"$ref": "c"}), ("bad-ref", {"$ref": True, "$id": 1}),
                     ("id", {"$id": None}), ("custom", {"$example": "ok", "other": True}),
                     ("type-string", {"$type": "string"}), ("type-int", {"$type": 2})):
        field = "zipCode" if key.startswith("type") else "v"
        result.append(read(key, "query" if key.startswith("type") else "ordinary", {field: obj}, {field: obj}))
    for extra in ({}, {"$options": "ix"}):
        raw = {"$regex": {"$regularExpression": {"pattern": "foo*", "options": ""}}, **extra}
        result.append(read("filter" + ("-options" if extra else ""), "query", raw, {"$regex": Regex("foo*"), **extra}))
    rejected = {
        "oid-number": {"$oid": 1}, "number-int": {"$numberInt": 3},
        "oid-extra": {"$oid": OID, "x": 1}, "time-missing": {"$timestamp": {"t": 1}},
        "binary-missing": {"$binary": {"base64": "eA=="}}, "time-extra": {"$timestamp": {"t": 1, "i": 1, "x": 1}},
        "regex-missing": {"$regularExpression": {"pattern": "foo*"}}, "uuid-invalid": {"$uuid": "short"},
    }
    for key, obj in rejected.items():
        result.append(read(key, "reject", {"v": obj}, None))
    for n in (-2**63, -2**31 - 1, -2**31, 2**31 - 1, 2**31, 2**63 - 1):
        expected = n if -2**31 <= n < 2**31 else Long(n)
        result.append(read("int" + str(n), "integer", {"v": n}, {"v": expected}))
    for n in (-2**63 - 1, 2**63):
        result.append(read("overflow" + str(n), "overflow", {"v": n}, {"v": float(n)}))
    result.append(read("float", "number", '{"exp":1e1,"frac":1.0}', {"exp": 10.0, "frac": 1.0}))
    result.append(write("epoch", "epoch", {"d": Millis(0)}, {"d": {"$date": EPOCH}}, relaxed=True))
    dates = {"last": Millis(-1), "first": Millis(1), "year10000": Millis(253402300800000)}
    rendered = {"last": {"$date": {"$numberLong": "-1"}}, "first": {"$date": "1970-01-01T00:00:00.001Z"},
                "year10000": {"$date": {"$numberLong": "253402300800000"}}}
    result.append(write("date-edges", "date_edges", dates, rendered, relaxed=True))
    result.append(read("date-edges-input", "date_edges", rendered, dates))
    for depth in (100, 200):
        text = '{"x":' * (depth - 1) + '{}' + '}' * (depth - 1)
        result.append(history("parse-depth-" + str(depth), call("init_from_json", "client.ejson_read_depth",
                      {"accepted": True, "document": nested(depth)}, json=text)))
    for form_name in ("canonical", "relaxed"):
        result.append(history(form_name + "-depth", call("as_" + form_name + "_extended_json",
                      "client.ejson_write_depth", 100, source=nested(100), inspectDepth=True)))
    return result
