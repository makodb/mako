"""Binary data formatting, subtype preservation and UUID round trips."""

from dataclasses import replace

from .aggregate_cases import published, run
from .array_cases import project
from .client import Client
from .conversion_cases import conversion, docs
from .histories import read_all
from .model import Model
from .terms import Binary, SourceReview, fail


UUID = {"type": "binData", "subtype": 4}
STANDARD = "00112233-4455-6677-8899-aabbccddeeff"


def identifiers():
    return docs(STANDARD, "0e3b9063-8abd-4eb3-9f9f-f4c59fd30a60", "867dee52-c331-484e-92d1-c56479b8e67e")


def uuids():
    return project(short={"$toUUID": "$v"}, named=conversion(UUID, format="uuid"),
                   numeric=conversion({"type": 5, "subtype": 4}, format="uuid"))


def text(form):
    return project(named=conversion("string", format=form), numeric=conversion(2, format=form))


def packets(form):
    return project(named=conversion("binData", format=form), numeric=conversion(5, format=form),
                   explicit=conversion({"type": "binData", "subtype": 0}, format=form))


def null_probe():
    step_list = run("uuid_null", docs(None), [project(value={"$toUUID": "$v"})])
    setup, attempt, read = step_list.steps
    review = SourceReview("convert.uuid_nonstring", fail())
    judged = replace(attempt, rules=(*attempt.rules, "convert.uuid_default"), review=review)
    return replace(step_list, steps=(setup, judged, read))


def histories():
    yield run("uuid", identifiers(), [uuids()])
    yield run("uuid_text", docs(Binary(bytes.fromhex(STANDARD.replace("-", "")), 4)),
              [text("uuid"), project(short={"$toString": "$v"})])
    yield run("uuid_nested", identifiers(), [project(roundtrip={"$toString": {"$toUUID": "$v"}})])
    for label, source, target, opts in (("uuid_from_binary", 0, UUID, {"format": "uuid"}),
                                        ("binary_from_uuid", 4, 5, {"format": "base64", "onError": "bad"})):
        b = Binary(bytes(range(16)), source)
        for suffix, options in (("", opts), ("_implicit", {})):
            h = run(label + suffix, docs(b), [project(out=conversion(target, **options))])
            yield published(h, "convert.binary_identity", [{"_id": 1, "out": b}])
        same = UUID if source else "binData"
        yield run(label + "_same", docs(b), [project(out=conversion(same))])
    yield null_probe()
    for form, inputs in (("base64", ["AA==", "AAE=", "+//v", "hn3uUsMxSE6S0cVkebjmfg=="]),
                         ("base64url", ["-__v", "YWJj", "____"]), ("hex", ["001122", "9099", "00"]),
                         ("utf8", ["🚀a", "nul\0byte", "aé界"])):
        yield run(form + "_decode", docs(*inputs), [packets(form)])
        samples = {"base64": [b"\x00", b"\0\1", b"\xfb\xff\xef"],
                   "base64url": [b"\xfb\xff\xef", b"abc", b"\xff" * 3],
                   "hex": [b"\0\x11\x22", b"\x90\x99", b"\x00"],
                   "utf8": ["🚀a".encode(), b"nul\0byte", "aé界".encode()]}
        yield run(form + "_encode", docs(*(Binary(b) for b in samples[form])),
                  [text(form), project(short={"$toString": "$v"})])
    for i, (sample, target, opts) in enumerate((
            ("äöäöä", UUID, {"format": "uuid"}), (STANDARD, "binData", {"format": "uuid"}),
            (STANDARD, "binData", {"format": "base64"}), (123, {"type": "binData", "subtype": 0}, {}),
            ("hn3uUsMxSE6S0cVkebjmfg==", UUID, {"format": "base64"}))):
        yield run(f"bad_binary_{i}", docs(sample), [
            project(guard=conversion(target, onError="invalid", **opts)),
            project(result=conversion(target, **opts))])
    for i, bad in enumerate(("not-a-uuid", 42, STANDARD[:-1], "x" + STANDARD[1:])):
        yield run(f"bad_uuid_{i}", docs(bad), [project(value={"$toUUID": "$v"})])
    m = Model("uuid-write", "encoded_ids")
    m.issue({"insert": m.collection, "documents": identifiers()})
    stages = [{"$set": {"uid": {"$toUUID": "$v"}}}]
    m.issue({"update": m.collection, "updates": [{"q": {}, "u": stages, "multi": True}]})
    read_all(m)
    yield m.finish()


def clients():
    c = Client("uuid_conversion")
    c.insert(identifiers(), many=True)
    c.aggregate(uuids(), batchSize=2)
    yield c.finish()
    c = Client("binary_format")
    c.insert(docs(Binary(b"\0\1"), Binary(b"abc"), Binary(b"\xff\xff\xff")), many=True)
    c.aggregate(text("base64"), batchSize=2, wrapped=True)
    yield c.finish()
