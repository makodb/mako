"""UUID byte order, explicit operations and the existing-driver implicit codec option."""

from . import fail_points
from .bson_time import PROFILE, call
from .client import ClientHistory
from .driver_helpers import Program
from .pool_events import Check
from .terms import Binary, require

SUITE = "uuid-binary"
SOURCE = "drivers/bson-binary-uuid/uuid.md"
VALUE = "00112233-4455-6677-8899-aabbccddeeff"
LEGACY = ("javaLegacy", "csharpLegacy", "pythonLegacy")
FORMATS = ("standard", *LEGACY)
SETTINGS = ("default", *FORMATS, "unspecified")


def order(data, representation):
    """Each of the specified permutations is its own inverse."""
    require(len(data) == 16 and representation in FORMATS, "UUID byte order")
    if representation == "javaLegacy":
        return data[:8][::-1] + data[8:][::-1]
    if representation == "csharpLegacy":
        return data[:4][::-1] + data[4:6][::-1] + data[6:8][::-1] + data[8:]
    return data


def vector(fmt):
    return Binary(order(bytes.fromhex(VALUE.replace("-", "")), fmt), 4 if fmt == "standard" else 3)


def read(binary, fmt, *, explicit):
    if fmt in FORMATS and binary.subtype == (4 if fmt == "standard" else 3):
        return {"uuid": order(binary.data, fmt).hex()}
    return {"error": True} if explicit else binary


def histories():
    programs = []
    vectors = {fmt: vector(fmt) for fmt in FORMATS}
    for setting in SETTINGS:
        req = {"setting": setting, "database": "uuid_codec", "collection": "records"}
        explicit = "standard" if setting == "default" else setting
        expected = {"encoded": vectors.get(explicit, {"error": True}),
                    "decoded": {fmt: read(v, explicit, explicit=True) for fmt, v in vectors.items()},
                    "serializationError": setting not in FORMATS,
                    "stored": [{"_id": vectors[setting]}] if setting in FORMATS else []}
        rules = ("client.uuid_explicit", "client.uuid_implicit_write")
        check = Check("insert", {**req, "native": VALUE, "inputs": vectors}, rules, expected)
        programs.append(Program("uuid_write_" + setting, (check,), fail_points.PROFILE, SUITE, len(programs)))
        for legacy in LEGACY:
            values = {"standard": vectors["standard"], "legacy": vectors[legacy]}
            result = {"stored": values,
                      "decoded": {k: read(v, setting, explicit=False) for k, v in values.items()}}
            check = Check("find", {**req, "pair": values}, ("client.uuid_implicit_read",), result)
            name = "uuid_read_" + setting + "_" + legacy
            programs.append(Program(name, (check,), fail_points.PROFILE, SUITE, len(programs)))
    return programs


def local():
    """libbson preserves binary subtypes. The caller supplies the byte order."""
    programs = []
    for fmt in FORMATS:
        binary = vector(fmt)
        # Length, binary type, key v, payload length, subtype, payload, EOO.
        raw = Binary(bytes.fromhex("1d00000005760010000000") + bytes([binary.subtype]) + binary.data + b"\0")
        payload = Binary(binary.data)
        write = call("append_binary", "client.uuid_binary", {"accepted": True, "document": raw},
                     payload=payload, legacy=fmt in LEGACY)
        readback = call("iter_binary", "client.uuid_binary", {"subtype": binary.subtype, "payload": payload},
                        source=raw)
        programs.append(ClientHistory("bson-uuid-" + fmt, (write, readback), profile=PROFILE))
    return programs
