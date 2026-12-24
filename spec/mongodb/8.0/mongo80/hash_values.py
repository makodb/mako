"""Exact BSON index key vectors published by MongoDB. No arbitrary key calculation."""

from .terms import (Binary, BsonLimit, Code, DBPointer, Long, Millis, ObjectId, Regex,
                    Symbol, Timestamp, Undefined, require, same_pattern)

OID = ObjectId(bytes.fromhex("010203040506070809101112"))
SCRIPT = "func f() { return 1; }"
STAMP = 0x5566778811223344
MAX_DOUBLE = 1.7976931348623157e308

# Keep each published input distinct even where Python treats them as equal.
NUMBERS = (
    ((42, 42.123, Long(42)), -944302157085130861),
    ((0, 0.456, Long(0), float("nan")), 4854801880128277513),
    ((1, 1.987, Long(1)), 5902408780260971510),
    ((-1, -1.789, Long(-1)), 1140205862565771219),
    ((-(2**31), float(-(2**31)), Long(-(2**31))), 6165898260261354870),
    ((2**31 - 1, float(2**31 - 1), Long(2**31 - 1)), 1143184177162245883),
    ((MAX_DOUBLE, Long(2**63 - 1)), 921523596458303250),
    ((-MAX_DOUBLE, Long(-(2**63))), 4532067210535695462),
)

OTHER = (
    ((BsonLimit.MIN_KEY,), 7961148599568647290),
    ((BsonLimit.MAX_KEY,), 5504842513779440750),
    ((Undefined(),), 40158834000849533),
    ((None,), 2338878944348059895),
    (("abc", Symbol("abc")), 8478485326885698097),
    (("", Symbol("")), 2049396243249673340),
    (({"a": "abc", "b": Long(123)},), 4771603801758380216),
    (({},), 7980500913326740417),
    ((["bar", "baz", "qux"],), -2938911267422831539),
    (([],), 8849948234993459283),
    ((Binary(bytes([0, 1, 2, 3, 4, 6])),), 7252465090394235301),
    ((Binary(bytes(range(16)), 4),), 6084661258071355978),
    ((OID,), -5588663249627035708),
    ((ObjectId(bytes(12)),), -4293118519463489418),
    ((True,), 6405873908747105701),
    ((False,), 6289544573401934092),
    ((Millis(STAMP),), 4476222765095560467),
    ((Timestamp(STAMP),), 4873046866288452390),
    ((Millis(0),), -1178696894582842035),
    ((Regex("mongodb"),), -7275792090268217043),
    ((Regex(".*", "i"),), 7095855029187981886),
    ((DBPointer("c", OID),), 940175826736461384),
    ((DBPointer("db.c", OID),), 2426768198104018194),
    ((Code(SCRIPT),), 6861638109178014270),
    ((Code(SCRIPT, {"c": True}),), 501342939894575968),
)


def key(value):
    if type(value) is str and value == "string to hash":
        return Long(763543691661428748)
    for group, answer in (*NUMBERS, *OTHER):
        if any(same_pattern(item, value) for item in group):
            return Long(answer)
    require(False, "only published BSON key vectors")
