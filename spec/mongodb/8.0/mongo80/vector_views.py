"""Local libbson typed vector programs derived from the public canonical bytes."""

from struct import unpack

from .bson_time import PROFILE, call
from .bson_vectors import PROSE
from .client import ClientHistory
from .terms import Binary, Kind, Long, require


SUITE = "bson-vectors"
TYPES = ("int8", "float32", "packed_bit")
ARRAY = "client.vector_from_array"
VIEW = "client.vector_const_view"
UNPACK = "client.vector_to_array"
WRITE = "client.vector_write_packed"


def elements(dtype, payload):
    data = payload[2:]
    if dtype == "float32":
        return list(unpack(f"<{len(data) // 4}f", data))
    if dtype == "int8":
        return [x - 256 if x >= 128 else x for x in data]
    require(dtype == "packed_bit", "known vector dtype")
    return [(data[i // 8] >> (7 - i % 8)) & 1 for i in range(8 * len(data) - payload[1])]


def encode(dtype, items, document=None, *, code=None):
    value = {"accepted": code is None, "document": Binary(document if code is None else b"\x05\0\0\0\0")}
    if code is not None:
        value.update(vectorError=True, code=code, message=Kind.NONEMPTY)
    return call(f"append_vector_{dtype}_from_array", ARRAY, value, items=items)


def view(dtype, payload, accepted):
    return call(f"vector_{dtype}_const_view_from_iter", VIEW, accepted, vector=payload)


def extract(dtype, payload):
    return call(f"append_array_from_vector_{dtype}", UNPACK, {"items": elements(dtype, payload)})


def example(row):
    dtype = row["dtype_alias"].lower()
    steps = []
    if "canonical_bson" in row:
        raw = bytes.fromhex(row["canonical_bson"])
        value = Binary(raw[17:-1], 9)
        if row["valid"]:
            # The C packed array API takes logical bits, unlike a byte-vector constructor.
            items = elements(dtype, value.data) if dtype == "packed_bit" else [
                float(x["$numberDouble"]) if type(x) is dict else x for x in row["vector"]]
            steps.append(encode(dtype, items, raw))
        for kind in TYPES:
            defined = kind == dtype and row["valid"]
            steps.append(view(kind, value, defined))
            if defined:
                steps.append(extract(dtype, value.data))
    elif dtype == "int8" or (dtype == "packed_bit" and row.get("padding", 0) == 0):
        # Array bounds and element types are checked before the destination is modified.
        code = 1 if any(type(x) is not int for x in row["vector"]) else 2
        steps.append(encode(dtype, row["vector"], code=code))
    else:
        require(dtype == "packed_bit" and row["padding"] < 0, "unaccounted numeric-only case")
        return None  # libbson has no array API accepting a negative padding argument.
    return ClientHistory(f'bson-vector-{dtype}-{row["index"]}', tuple(steps), profile=PROFILE)


def packed(name, bit_count, data):
    """One whole write initializes all data. Check the last byte and an overrun."""
    padding = (-bit_count) % 8
    require(bit_count > 0 and len(data) * 8 == bit_count + padding, "one complete packed write")
    expected = data[:-1] + bytes((data[-1] & (255 << padding),))
    vector = Binary(bytes((0x10, padding)) + expected, 9)
    def write(source, offset, success):
        return call("vector_packed_bit_view_write_packed", WRITE, {"accepted": success, "vector": vector},
                    data=Binary(source), offset=offset)
    return ClientHistory("bson-vector-write-" + name, (
        call("append_vector_packed_bit_uninit", WRITE, True, bits=bit_count),
        write(data, 0, True), write(b"\xff", len(data), False)), profile=PROFILE)


def boundaries():
    raw = bytes.fromhex
    signed = raw("1600000005766563746F720004000000090300807F00")
    bits = raw("1500000005766563746F720003000000091004A000")
    return ClientHistory("bson-vector-boundaries", (
        encode("int8", [Long(-128), Long(127)], signed),
        view("int8", Binary(signed[17:-1], 9), True), extract("int8", signed[17:-1]),
        encode("packed_bit", [True, False, Long(1), 0], bits),
        encode("packed_bit", [1, 2], code=2), encode("float32", [1.0, 2], code=1),
        view("packed_bit", PROSE[0], True), extract("packed_bit", PROSE[0].data),
        view("packed_bit", PROSE[1], False), view("packed_bit", Binary(PROSE[0].data), False),
        view("packed_bit", Binary(b"\x10", 9), False), view("int8", Binary(b"", 9), False),
        view("float32", Binary(b"\x27\x80", 9), False)), profile=PROFILE)


def histories(rows):
    programs = [p for r in rows if (p := example(r)) is not None]
    return [*programs, boundaries(), packed("one", 1, b"\xff"), packed("thirteen", 13, b"\xff\xff"),
            packed("aligned", 16, b"\x01\xff")]
