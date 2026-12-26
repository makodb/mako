"""Extended JSON binary padding and embedded DBRef field order."""

from dataclasses import replace

from . import extended_json as ej
from .terms import Binary, Long, ObjectId


def padding():
    examples = ((b"", ""), (b"\xfb", "+w=="), (b"\xfb\xff", "+/8="), (b"\xfb\xff\x01", "+/8B"))
    for subtype in (0, 0x80):
        for raw, encoded in examples:
            tag = f"base64-{subtype}-{len(raw)}"
            value = {"v": Binary(raw, subtype)}

            def wrapper(data):
                return {"v": {"$binary": {"base64": data, "subType": f"{subtype:02x}"}}}

            yield ej.read(tag + "-parse", "padding", wrapper(encoded), value)
            for relaxed in (False, True):
                suffix = "-relaxed" if relaxed else "-canonical"
                yield ej.write(tag + suffix, "padding", value, wrapper(encoded), relaxed=relaxed)
            if encoded.endswith("="):
                yield ej.read(tag + "-unpadded", "unpadded", wrapper(encoded.rstrip("=")), None)


def inspect(plan, document):
    step, = plan.steps
    expected = step.expect.fields
    value = {**expected["value"], "referenceKeys": list(document["link"])}
    expect = replace(step.expect, fields={**expected, "value": value})
    return replace(plan, steps=(replace(step, request={**step.request, "inspectReference": True}, expect=expect),))


def references():
    oid = {"$oid": ej.REF}
    for with_db in (False, True):
        db = {"$db": "test"} if with_db else {}
        for extras in (False, True):
            tail = {"z": "first", "a": True} if extras else {}
            doc = {"link": {"$ref": "parts", "$id": ObjectId(bytes.fromhex(ej.REF)), **db, **tail}}
            value = {"link": {"$ref": "parts", "$id": oid, **db, **tail}}
            name = "reference-" + ("database" if db else "local") + ("-extra" if extras else "")
            yield inspect(ej.read(name + "-parse", "reference", value, doc), doc)
            for relaxed in (False, True):
                suffix = "-relaxed" if relaxed else "-canonical"
                yield inspect(ej.write(name + suffix, "reference", doc, value, relaxed=relaxed), doc)

    # A direct BSON reader has no DBRef class. Keep the given order on
    # ingestion even if a native object mapper might reorder these keys.
    for i, obj in enumerate(({"$id": {"$numberLong": "8"}, "$ref": "parts"},
                             {"$ref": "parts", "absent": True}, {"$ref": False, "$id": None},
                             {"$ref": "parts", "$id": None, "$db": None})):
        data = {"$id": Long(8), "$ref": "parts"} if i == 0 else obj
        doc = {"link": data}
        yield inspect(ej.read("reference-shape-" + str(i), "reference_shape", {"link": obj}, doc), doc)


def histories():
    yield from padding()
    yield from references()
