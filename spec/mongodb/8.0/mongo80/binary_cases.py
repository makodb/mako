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


def target(subtype):
    return {"type": "binData", "subtype": subtype}


def boundaries():
    sample = bytes.fromhex("867DEE52C331484E92D1C56479B8E67E")
    url = ["", "YQ", "YWE", "YWFh", "YWFhYQ", "-w", "-_8", "foo-_bar", "hn3uUsMxSE6S0cVkebjmfg"]
    data = [b"", b"a", b"aa", b"aaa", b"aaaa", b"\xfb", b"\xfb\xff", b"~\x8a>\xfd\xb6\xab", sample]
    yield "url_decode", docs(*url), packets("base64url")
    yield "url_encode", docs(*(Binary(b) for b in data)), text("base64url")
    yield "hex_letters", docs("aABbCCdd", "867DEE52C331484E92D1C56479B8E67E"), packets("hex")
    yield "hex_upper", docs(Binary(b"\xaa\xbb\xcc\xdd"), Binary(sample)), text("hex")
    yield "utf8_guard", docs(Binary(b"\xe2\x82"), Binary(b"\xe2\x82\xac")), project(
        out=conversion("string", format="utf8", onError="invalid"))
    yield "uuid_absent", [{"_id": 1}], project(
        short={"$toUUID": "$v"}, full=conversion(UUID, format="uuid"),
        explicit=conversion(UUID, format="uuid", onNull="absent"))
    yield "uuid_base64", docs(Binary(sample, 4)), text("base64")
    yield "fixed_size", docs("AAAAAAAAAAAAAAAAAAAAAA==", "hn3uUsMxSE6S0cVkebjmfg=="), project(
        legacy=conversion(target(3), format="base64"), digest=conversion(target(5), format="base64"))
    for subtype in (0, 4):
        yield f"auto_{subtype}", docs(Binary(sample, subtype)), project(out=conversion("string", format="auto"))
    for source, dest in ((4, 255), (255, 0)):
        yield f"user_{source}_{dest}", docs(Binary(sample, source)), project(out=conversion(target(dest)))


def invalid_targets():
    generic = target(0)
    for subtype in (2, 6, 7):
        yield f"restricted_{subtype}", generic, target(subtype), "convert.restricted"
    yield "field", "$generic", "$column", "convert.restricted"
    yield "constant", target({"$add": [2, -2]}), target({"$add": [6, 1]}), "convert.restricted"
    yield "computed", target({"$add": ["$a", "$c"]}), target({"$add": ["$a", "$b"]}), "convert.restricted"
    yield "low", generic, target(-1), "convert.subtype_range"
    yield "high", generic, target(900), "convert.subtype_range"
    yield "fraction", generic, target(1.5), "convert.subtype_integer"
    yield "text", generic, target("0"), "convert.subtype_number"


def denials():
    def b64(dest, path="$s"):
        return conversion(dest, path, format="base64")

    for name, control, invalid, rule in invalid_targets():
        yield name, b64(control), b64(invalid), rule
    for subtype in (3, 5):
        for size in (4, 6):
            dest = target(subtype)
            bad = b64(dest, "$short" if size == 4 else "$s")
            yield f"size_{subtype}_{size}", b64(dest, "$zero"), bad, "convert.fixed_size"
    yield "format", b64("string", "$v"), conversion("string"), "convert.missing_format"
    yield "utf8", conversion("string", "$euro", format="utf8"), conversion("string", format="utf8"), "convert.utf8_error"
    for key in ("length", "plus", "slash"):
        yield ("url_" + key, conversion("binData", "$url", format="base64url"),
               conversion("binData", "$" + key, format="base64url"), "convert.url_invalid")


def trials(*, driver):
    from .operator_trials import Subject, calculated
    row = {"_id": 1, "s": "abcdefgh", "short": "AAAAAA==", "zero": "AAAAAAAAAAAAAAAAAAAAAA==",
           "generic": target(0), "column": target(7), "a": 2, "b": 5, "c": -2,
           "v": Binary(b"\xe2\x82"), "euro": Binary(b"\xe2\x82\xac"), "length": "BadLength",
           "url": "foo-_bar", "plus": "Has+plus", "slash": "Has/Solidus"}
    for key, control, invalid, rule in denials():
        subject = Subject("expression", "$convert", "binary_" + key)
        yield calculated(subject, [row], project(result=control), project(result=invalid), rule, driver=driver)


def histories():
    for label, rows, stages in boundaries():
        history = run(label, rows, [stages])
        if label.startswith("auto_"):
            yield published(history, "convert.listed_formats", fail())
        elif label.startswith("user_"):
            yield published(history, "convert.binary_identity", [{"_id": 1, "out": rows[0]["v"]}])
        else:
            yield history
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
    for label, rows, stages in boundaries():
        c = Client("binary_" + label)
        c.insert(rows, many=True)
        c.aggregate(stages)
        c.find({}, sort={"_id": 1})
        yield c.finish()
    c = Client("uuid_conversion")
    c.insert(identifiers(), many=True)
    c.aggregate(uuids(), batchSize=2)
    yield c.finish()
    c = Client("binary_format")
    c.insert(docs(Binary(b"\0\1"), Binary(b"abc"), Binary(b"\xff\xff\xff")), many=True)
    c.aggregate(text("base64"), batchSize=2, wrapped=True)
    yield c.finish()
