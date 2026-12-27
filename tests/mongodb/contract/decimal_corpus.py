"""Verify libbson's Decimal128 examples against the pure value model and codec."""

import json

import bsoncodec
from mongo80 import decimal128
from mongo80.terms import Decimal128


def verify(doc, path):
    if int(doc["bson_type"], 16) != 19 or doc["test_key"] != "d" or doc.get("decodeErrors"):
        raise ValueError(f"unexpected decimal corpus schema {path}")
    valid = doc.get("valid", [])
    errors = doc.get("parseErrors", [])
    for case in valid:
        place = f'{path} {case["description"]}'
        canonical = bytes.fromhex(case["canonical_bson"])
        value = bsoncodec.decode(canonical)
        if list(value) != ["d"] or type(value["d"]) is not Decimal128 or bsoncodec.encode(value) != canonical:
            raise ValueError(f"decimal round trip failed for {place}")
        expected = json.loads(case["canonical_extjson"])["d"]["$numberDecimal"]
        if decimal128.render(value["d"]) != expected:
            raise ValueError(f"incorrect decimal formatting for {place}")
        for form in ("canonical_extjson", "degenerate_extjson"):
            if form in case:
                text = json.loads(case[form])["d"]["$numberDecimal"]
                parsed = decimal128.parse(text)
                if decimal128.render(parsed) != expected or (not case.get("lossy") and parsed != value["d"]):
                    raise ValueError(f"incorrect decimal parsing for {place}")
        if "degenerate_bson" in case:
            # Preserve all bits even when text cannot distinguish two encodings.
            raw = bytes.fromhex(case["degenerate_bson"])
            if bsoncodec.encode(bsoncodec.decode(raw)) != raw:
                raise ValueError(f"loss of decimal bits for {place}")
    for case in errors:
        try:
            decimal128.parse(case["string"])
        except decimal128.InvalidDecimal:
            continue
        raise ValueError(f'unrejected decimal text in {path} {case["description"]}')
    return {"path": path, "valid": len(valid), "parseErrors": len(errors),
            "alternateText": sum("degenerate_extjson" in v for v in valid),
            "lossyText": sum(bool(v.get("lossy")) for v in valid),
            "alternateBson": sum("degenerate_bson" in v for v in valid)}


def extract(root):
    for path in sorted((root / "src/libbson/tests/json/bson_corpus").glob("decimal128-*.json")):
        yield verify(json.loads(path.read_bytes()), path.relative_to(root).as_posix())
