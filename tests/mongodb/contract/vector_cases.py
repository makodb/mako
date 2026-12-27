"""Review the vector fixtures shipped by libbson independently of the tested codec."""

import json
import struct


ROOT = "src/libbson/tests/json/bson_binary_vector"
DTYPES = {"INT8": 0x03, "FLOAT32": 0x27, "PACKED_BIT": 0x10}


def pack(dtype, values, padding):
    """Strict metadata-aware encoder. Reject writes into the ignored low bits."""
    if type(padding) is not int or not 0 <= padding <= 7 or padding and (
            dtype != "PACKED_BIT" or not values):
        raise ValueError("bad vector padding")
    data = bytearray([DTYPES[dtype], padding])
    if dtype == "FLOAT32":
        for x in values:
            if isinstance(x, dict):
                if x not in ({"$numberDouble": "-Infinity"}, {"$numberDouble": "Infinity"}):
                    raise ValueError("unexpected extended double")
                x = float(x["$numberDouble"])
            if type(x) not in (int, float):
                raise ValueError("float required")
            data.extend(struct.pack("<f", x))
    else:
        signed = dtype == "INT8"
        for x in values:
            if type(x) is not int or not (-128 <= x < 128 if signed else 0 <= x < 256):
                raise ValueError("out of range or noninteger byte")
            data.append(x & 255)
        if data[-1] & ((1 << padding) - 1):
            raise ValueError("nonzero ignored bits")
    return bytes(data)


def envelope(payload):
    field = b"\x05vector\x00" + struct.pack("<I", len(payload)) + b"\x09" + payload
    return struct.pack("<I", len(field) + 5) + field + b"\x00"


def valid_binary(dtype, payload):
    if len(payload) < 2 or payload[0] != DTYPES[dtype]:
        return False
    padding = payload[1]
    if dtype == "PACKED_BIT":
        return padding == 0 or (padding <= 7 and len(payload) > 2 and not payload[-1] & ((1 << padding) - 1))
    return padding == 0 and (dtype != "FLOAT32" or (len(payload) - 2) % 4 == 0)


def review(row):
    dtype = row["dtype_alias"]
    if row["dtype_hex"] != f"0x{DTYPES[dtype]:02X}" or type(row["valid"]) is not bool:
        raise ValueError("unexpected vector metadata")
    encoded = raw = None
    if "vector" in row:
        try:
            encoded = pack(dtype, row["vector"], row.get("padding", 0))
        except ValueError:
            if row["valid"]:
                raise
        else:
            if not row["valid"]:
                raise ValueError("unexplained invalid vector input")
    if "canonical_bson" in row:
        raw = bytes.fromhex(row["canonical_bson"])[17:-1]
        if envelope(raw).hex().upper() != row["canonical_bson"] or valid_binary(dtype, raw) != row["valid"]:
            raise ValueError("unexpected vector envelope or metadata")
        if raw[0] != DTYPES[dtype] or raw[1] != row.get("padding", 0):
            raise ValueError("inconsistent dtype or padding")
    if row["valid"] and (encoded is None or encoded != raw):
        raise ValueError("vector canonical bytes disagree")
    if "vector" not in row and raw is None:
        raise ValueError("missing both directions")


def extract(root):
    rows = []
    for dtype in DTYPES:
        name = f"{ROOT}/{dtype.lower()}.json"
        text = (root / name).read_text()
        suite = json.loads(text)
        starts = [n for n, s in enumerate(text.splitlines(), 1) if s == "    {"]
        if suite["test_key"] != "vector":
            raise ValueError("vector test key")
        for index, (case, line) in enumerate(zip(suite["tests"], starts, strict=True)):
            if case["dtype_alias"] != dtype:
                raise ValueError("unexpected vector suite")
            review(case)
            rows.append({"source": "libmongoc/" + name, "line": line, "index": index, **case})
    if (len(rows), sum(r["valid"] for r in rows), sum("vector" in r for r in rows),
            sum("canonical_bson" in r for r in rows)) != (23, 9, 21, 16):
        raise ValueError("vector fixture coverage changed")
    return rows
