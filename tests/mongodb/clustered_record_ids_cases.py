"""The ordered binary RecordId exposed by clustered collections."""
from datetime import datetime
import math

from bson import Binary, Code, DBRef, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from clustered_collections_cases import NAMED
from clustered_reads_cases import META
from collation_indexes_cases import SIMPLE, WEAK
from collation_views_cases import locale

DB = "clustered_record_ids"


def integers():
    for p in [0, 1, 2, 7, 8, 15, 16, 23, 24, 31, 32, 39, 47, 52, 53, 55, 56, 62, 63]:
        for offset in [-1, 0, 1]:
            for sign in [-1, 1]:
                number = sign * (2**p + offset)
                if -(2**63) <= number < 2**63:
                    yield number
                    yield Int64(number)


def doubles():
    yield from [float("-inf"), float("inf"), float("nan"), -0.0, -1.25, -0.9, -0.01, 1e30, 1e32, 0.1, 1.5,
                0.5, 7.5, 1 / 3, 1 / 4, 123.45, 127.1, 128.2, 4096.25, 0.002, 1e-100, 1e-300, 5e-324]
    for exp in [-1074, -1050, -1022, -1000, -300, -256, -255, -254, -1, 0, 1, 7, 8, 13, 29, 34, 49, 50, 51,
                52, 53, 56, 62, 63, 64, 100, 1023]:
        for n in [2.**exp, math.nextafter(2.**exp, 0), 1.673 * 2.**exp]:
            yield n
            yield -n


def decimals():
    for text in ["NaN", "Infinity", "0", "0.01", "1", "1.25", "1.15", "12345.678", "1.234567891234567891",
                 "9.2345", "12345678901234567890", "0.000001111111111111111", "1.234567890123456",
                 "1.00000000000000000001", "1.0000000000000002", "1.0000000000000003", "1.00000000000001",
                 "1.11111111111111111", "125.00000000000000000009", "65536.789", "9007199254740993.4",
                 "2147483647.1256789012345678", "9999999999999999.5", "9223372036854775806.2",
                 "9223372036854775809", "12345678901234567890", "100000000000000000001",
                 "0.9999999999999999999", "9999999999999.89", "12345678901234.5", "12345678901234.9",
                 "123456789012345.6", "999999999999999.7", "1000000000000000.7", "2251799813685247.8",
                 "4503599627370495.999", "4503599627370496.1", "4503599627370496.5", "4503599627370496.9",
                 "10000000000000000.1", "123456789012345678.90", "72057594037927935.2",
                 "72057594037927936.2", "72057594037927936.000001", "9223372036854775807.999",
                 "9223372036854775808.001", "1.797693134862315708145274237317045e308", "1.8e308",
                 "9.999999999999999999999999999999999e6144", "1.23e-312", "2.2250738585072013e-308"]:
        yield Decimal128(text)
        yield Decimal128("-" + text)
    for exp in [-6176, -6143, -3000, -500, -324, -323, -320, -308, -301, -100, -78, -77, -76, -20, -1, 0,
                7, 14, 15, 16, 17, 18, 19, 20, 23, 30, 32, 100, 308, 309, 3000, 6100]:
        yield Decimal128("1e" + str(exp))
        if exp >= -6143:
            yield Decimal128("1.234567890123456789012345678901234e" + str(exp))


def other():
    return [
        MinKey(), None, "x", "A\x00B", "é", "🎯", "𐐀", "", {"a": 123}, {"B": "é", "x": [3, "C"]},
        {"a": {"cat": True}, "b": None}, {"a": 3.5}, {}, Binary(b"abc", 128), Binary(b"", 0),
        Binary(b"xyz" * 100, 0), Binary(b"a" * 254, 1), Binary(b"b" * 255, 1), Binary(b"abc", 2),
        ObjectId("65731480ABCD1212DEFE7703"), True, False, datetime(1969, 12, 31), datetime(1970, 1, 1),
        datetime(2100, 1, 1), Timestamp(42, 3), Code("abc"), Code("x", {"x": "X"}), MaxKey(),
        Regex("base", "im"), DBRef("books", "one"), [1, [True, "ok"], {"t": {"k": None}}],
    ]


def cases(name, values):
    for i in range(len(values)):
        yield f"{name}-{i}", {"find": name, "filter": {"n": i}, "projection": {"_id": 0},
                              "showRecordId": True}, []
    for i, opts in enumerate([{}, {"hint": {"n": 1}}, {"hint": "tenant"}, {"collation": SIMPLE}]):
        for batch in [0, 1, 101]:
            yield f"find-{name}-{i}-{batch}", {"find": name, "batchSize": batch, "projection": META, **opts}, []
            yield f"aggregate-{name}-{i}-{batch}", aggregate([{"$project": META}], batch, name, **opts), []


def additional_decimals():
    from random import Random

    generator = Random(80038)
    powers = [-6143, -322, -311, -308, -307, -200, -80, -78, -77, -75, -30, -1, 0,
              1, 2, 6, 10, 13, 14, 15, 16, 17, 18, 19, 20, 100, 300, 308, 309, 6144]
    for power in powers:
        for digits in [1, 2, 7, 11, 14, 15, 16, 17, 20, 30, 32, 33, 34]:
            for i in range(5):
                coefficient = generator.randrange(10**(digits - 1), 10**digits)
                if i % 2:
                    coefficient = -coefficient
                yield Decimal128(f"{coefficient}e{power + 1 - digits}")


def samples():
    values = list(additional_decimals())
    for i in range(0, len(values), 25):
        name = f"precision_{i}"
        docs = [{"_id": {"n": j, "v": v}, "label": str(v)} for j, v in enumerate(values[i:i + 25])]
        setup = [{"create": name, "clusteredIndex": NAMED}, {"insert": name, "documents": docs}]
        yield setup, [(name, {"find": name, "projection": {"_id": 0}, "showRecordId": True}, [])]


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            rows = []
            for name, items, loc in [
                ("integers", integers(), None), ("doubles", doubles(), None), ("decimals", decimals(), None),
                ("objects", other(), None), ("localized", other(), WEAK),
            ]:
                values = list(items)
                documents = [{"_id": {"v": value, "n": i}, "n": i} for i, value in enumerate(values)]
                setup = [{"create": name, "clusteredIndex": NAMED, **locale(loc)},
                         {"insert": name, "documents": documents},
                         {"createIndexes": name, "indexes": [{"key": {"n": 1}, "name": "n"}]}]
                rows += capture_pipeline(address, client, DB, setup, cases(name, values))
            for setup, group in samples():
                rows += capture_pipeline(address, client, DB, setup, group)
            return rows
        finally:
            conn.drop_database(DB)


def clustered_record_ids_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
