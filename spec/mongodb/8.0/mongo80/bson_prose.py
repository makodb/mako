"""BSON corpus prose tests for explicit byte lengths and duplicate document keys."""

from .bson_time import PROFILE, call
from .client import ClientHistory
from .terms import Binary, Kind


SUITE = "bson-prose"
NULL = "client.bson_null_keys"
DUP = "client.bson_duplicates"
FIND = "client.bson_duplicate_find"
VALIDATE = "client.bson_duplicate_validate"
JSON = "client.bson_duplicate_json"

EMPTY = bytes.fromhex("0500000000")
FIRST = bytes.fromhex("0e00000010666f6f000100000000")
BOTH = bytes.fromhex("1700000010666f6f000100000010666f6f000200000000")
NESTED = bytes.fromhex("0d000000036400050000000000")
TEXT = '{ "foo" : 1, "foo" : 2 }'


def result(raw, accepted=True):
    return {"accepted": accepted, "document": Binary(raw)}


def keys():
    outside = call("append_int32", NULL, result(EMPTY, False), key="a\0b", number=1)
    start = call("append_document_begin", NULL, True, key="d")
    inside = call("append_int32", NULL, result(EMPTY, False), key="a\0b", number=2)
    end = call("append_document_end", NULL, result(NESTED))
    bad = call("append_regex_w_len", NULL, result(NESTED, False), pattern="a\0b", options="i")
    return ClientHistory("bson-null-in-key-and-pattern", (outside, start, inside, end, bad), profile=PROFILE)


def strings():
    # A C options pointer has no length argument. Extended JSON does carry the full string.
    invalid = (r'{"a\u0000b":1}', r'{"d":{"a\u0000b":1}}',
               r'{"r":{"$regularExpression":{"pattern":"a\u0000b","options":"i"}}}',
               r'{"r":{"$regularExpression":{"pattern":"ab","options":"i\u0000m"}}}',
               r'{"r":{"$regex":"a\u0000b","$options":"i"}}', r'{"r":{"$regex":"ab","$options":"i\u0000m"}}')
    checks = [call("init_from_json", NULL, {"accepted": False, "message": Kind.NONEMPTY}, json=doc)
              for doc in invalid]
    good = ((r'{"s":"a\u0000b"}', "10000000027300040000006100620000"),
            ('{"r":{"$regularExpression":{"pattern":"ab","options":"i"}}}', "0d0000000b7200616200690000"))
    for doc, raw in good:
        checks.append(call("init_from_json", NULL, result(bytes.fromhex(raw)), json=doc))
    return ClientHistory("bson-null-extended-json", tuple(checks), profile=PROFILE)


def duplicates():
    # The raw BSON is deliberately kept out of a map at the observation boundary.
    encoded = (call("append_int32", DUP, result(FIRST), key="foo", number=1),
               call("append_int32", DUP, result(BOTH), key="foo", number=2))
    source = Binary(BOTH)
    iterate = [call("iter_next", DUP, {"key": "foo", "number": n}, **({"source": source} if n == 1 else {}))
               for n in (1, 2)]
    iterate.append(call("iter_next", DUP, False))
    lookup = [call("iter_find" + suffix, FIND, 1, source=source, key="FoO" if suffix == "_case" else "foo")
              for suffix in ("", "_case", "_w_len", "_descendant")]
    rebuild = [call("append_iter", DUP, result(doc), source=source, position=i)
               for i, doc in enumerate((FIRST, BOTH))]
    validation = [call("validate_with_error", VALIDATE, {"accepted": True}, source=source, flags=0),
                  call("validate_with_error", VALIDATE, {"accepted": True}, source=Binary(FIRST), flags=64),
                  call("validate_with_error", VALIDATE, {"accepted": False, "code": 64, "invalid": True,
                                                          "message": 'Duplicate element key: "foo"'},
                       source=source, flags=64)]
    json = [call("as_relaxed_extended_json", JSON, TEXT, source=source),
            call("init_from_json", JSON, result(BOTH), json='{ "foo": 1, "foo": 2 }')]
    return [ClientHistory("bson-duplicate-" + name, tuple(steps), profile=PROFILE)
            for name, steps in (("append", encoded), ("iterate", iterate), ("lookup", lookup),
                                ("roundtrip", rebuild), ("validation", validation), ("json", json))]


def histories():
    from . import extended_json, json_details
    return [keys(), strings(), *duplicates(), *extended_json.histories(), *extended_json.reader_release(),
            *json_details.histories()]
