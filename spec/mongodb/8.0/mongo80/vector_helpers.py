"""The numeric vector API and all three ignored-bit examples in the driver prose."""

from . import bson_vectors, vector_views
from .driver_helpers import Program
from .pool_events import Check
from .terms import Binary, Contains


SUITE = "vector-helpers"
RULE = "client.helper_vectors"
NAME = "helper-vector-padding"


def item(row):
    dtype = row["dtype_alias"]
    args = {"dtype": dtype, "padding": row.get("padding", 0)}
    if "vector" in row:
        args["numbers"] = [float(x["$numberDouble"]) if isinstance(x, dict) else x for x in row["vector"]]
    if "canonical_bson" in row:
        args["binary"] = Binary(bytes.fromhex(row["canonical_bson"])[17:-1], 9)
    return args


def decoded(value, dtype):
    data = value.data
    warning = dtype == "PACKED_BIT" and data[1] and data[-1] & ((1 << data[1]) - 1)
    items = list(data[2:]) if dtype == "PACKED_BIT" else vector_views.elements(dtype.lower(), data)
    return {"data": items, "padding": data[1], "dtype": dtype,
            "warnings": ["DeprecationWarning"] if warning else []}


def warns(case):
    payload = case["binary"].data
    # The observer warns only for a nonempty, otherwise well-formed packed vector.
    return (case["dtype"] == "PACKED_BIT" and len(payload) > 2 and payload[0] == 16
            and 0 < payload[1] <= 7 and bool(payload[-1] & ((1 << payload[1]) - 1)))


def program(rows):
    args = [item(r) for r in rows]
    # This is the prose's one-bit example, independent of the two-byte JSON case.
    a, b, c = bson_vectors.PROSE
    args.extend([{"dtype": "PACKED_BIT", "padding": 7, "numbers": [255], "binary": b},
                 {"dtype": "PACKED_BIT", "padding": 7, "numbers": [128], "binary": a}])
    req = {"database": "public_vectors", "collection": "samples", "cases": args}
    encoded, documents, results = [], [], []
    for i, (row, case) in enumerate(zip([*rows, {"valid": False}, {"valid": True}], args, strict=True)):
        if "numbers" in case:
            value = case["binary"] if row["valid"] else False
            encoded.append({"case": i, "value": value})
            if value:
                documents.append({"_id": i, "encoded": value})
        if "binary" in case:
            raw = case["binary"]
            documents.append({"_id": i + 100, "binary": raw})
            if row["valid"] or warns(case):
                results.append({"case": i, "value": decoded(raw, case["dtype"])})
            else:
                results.append({"case": i, "value": False})
    events = [{"databaseName": req["database"], "command": Contains(cmd)} for cmd in (
        {"insert": req["collection"], "documents": documents, "ordered": True},
        {"find": req["collection"], "filter": {}, "sort": {"_id": 1}})]
    expect = {"events": events, "encoded": encoded, "decoded": results,
              "documents": sorted(documents, key=lambda d: d["_id"]),
              "equality": {"bytes12": a == b, "bytes13": a == c, "vector12": False, "vector13": True}}
    return Program(NAME, (Check("insert", req, (RULE,), expect),), "replica", "bson-binary-vector/prose", 0)
