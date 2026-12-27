"""Direct BSON to Extended JSON obligations from the driver corpus."""

from json import loads

from .bson_time import PROFILE, call
from .client import ClientHistory
from .terms import Binary, require


SUITE = "bson-corpus"
CANONICAL = "client.corpus_canonical"
RELAXED = "client.corpus_relaxed"
DEGENERATE = "client.corpus_degenerate"
CONVERTED = "client.corpus_deprecated"
DECODE = "client.corpus_decode_error"
PARSE = "client.corpus_parse_error"
DECIMAL = "client.corpus_decimal_error"


def json_value(text):
    """Discard insignificant escaping, object order and whitespace, never type tags or array order."""
    def pairs(items):
        require(len(dict(items)) == len(items), "duplicate JSON property in a corpus conversion")
        return {"object": [[k, v] for k, v in sorted(items)]}

    def number(s):
        v = float(s)
        require(-float("inf") < v < float("inf"), "non-finite JSON number")
        return {"double": v.hex()}

    return loads(text, object_pairs_hook=pairs, parse_float=number, parse_constant=number)


def directions(row):
    if row["group"] == "decodeErrors":
        yield "decode", call("init_static", DECODE, {"rejected": True}, bson=Binary(bytes.fromhex(row["bson"])))
        return
    if row["group"] == "parseErrors":
        if row["type"] == "0x13":
            yield "decimal", call("decimal128_from_string", DECIMAL, {"accepted": False, "nan": True},
                                  decimal=row["string"])
        else:
            require(row["type"] in ("0x00", "0x05"), "unreviewed parse error type")
            yield "parse", call("new_from_json", PARSE, {"accepted": False}, json=row["string"])
        return
    require(row["group"] == "valid", "unknown corpus direction")
    canonical = row["canonical_extjson"]
    raw = Binary(bytes.fromhex(row["canonical_bson"]))
    lossy = row.get("lossy", False)
    for prefix, value, rule in (("canonical", raw, CANONICAL),
                                ("degenerate", row.get("degenerate_bson"), DEGENERATE),
                                ("converted", row.get("converted_bson"), CONVERTED)):
        if value is None:
            continue
        binary = value if type(value) is Binary else Binary(bytes.fromhex(value))
        js = row["converted_extjson"] if rule == CONVERTED else canonical
        yield prefix + "-render", call("as_canonical_extended_json", rule, {"json": json_value(js)}, bson=binary)
        if rule != CONVERTED and "relaxed_extjson" in row:
            yield prefix + "-relax", call("as_relaxed_extended_json", RELAXED,
                                          {"json": json_value(row["relaxed_extjson"])}, bson=binary)
    for prefix, rule in (("canonical", CANONICAL), ("degenerate", DEGENERATE), ("converted", CONVERTED)):
        key = prefix + "_extjson"
        if key not in row:
            continue
        # A lossy representation can still be parsed. Do not require the original NaN payload.
        expected = {"accepted": True}
        if rule == CONVERTED:
            expected["bson"] = Binary(bytes.fromhex(row["converted_bson"]))
        elif not lossy:
            expected["bson"] = raw
        if rule == DEGENERATE:
            expected["json"] = json_value(canonical)
        yield prefix + "-parse", call("new_from_json", rule, expected, json=row[key], compare="bson" in expected,
                                      canonical=rule == DEGENERATE)
    if "relaxed_extjson" in row:
        text = row["relaxed_extjson"]
        yield "relaxed-parse", call("new_from_json", RELAXED, {"accepted": True, "json": json_value(text)},
                                    json=text, relaxed=True)


def document(tag, payload):
    # All three selected parser examples use one top-level field named "a".
    element = bytes([tag]) + b"a\0" + payload
    return Binary((5 + len(element)).to_bytes(4, "little") + element + b"\0")


def release(row):
    """Derive the extra 2.6.1 predictions from the documented exclusions and C conversion rules."""
    issue = row.get("releaseSkip")
    if issue == "CDRIVER-1879":
        text = row["canonical_extjson"]
        value = loads(text)["a"]
        source, separator, _ = value["$code"].partition("\0")
        scope = "$scope" in value
        require(separator and (not scope or value["$scope"] == {}), "embedded null in code with optional empty scope")
        code = source.encode("utf-8") + b"\0"
        payload = len(code).to_bytes(4, "little") + code
        if scope:
            payload = (len(payload) + 9).to_bytes(4, "little") + payload + b"\x05\0\0\0\0"
        output = {"accepted": True, "bson": document(15 if scope else 13, payload)}
        yield "canonical-parse_261", call("new_from_json", "client.corpus_code_261", output,
                                          json=text, compare=True, canonical=False)
    elif issue == "CDRIVER-3500":
        spelling = loads(row["canonical_extjson"])["d"]["$numberDouble"]
        digits = format(float(spelling), ".20g")
        require(digits.lstrip("-").isdigit(), "integral fixed notation for selected doubles")
        rendered = json_value('{"d":{"$numberDouble":"' + digits + '.0"}}')
        yield "canonical-render_261", call("as_canonical_extended_json", "client.corpus_double_261",
                                           {"json": rendered}, bson=Binary(bytes.fromhex(row["canonical_bson"])))
    elif issue == "CDRIVER-2223":
        text = row["string"]
        stamp = loads(text)["a"]["$date"]
        require(type(stamp) is int and stamp == 42, "legacy numeric date fixture")
        yield "parse_261", call("new_from_json", "client.corpus_date_261", {"accepted": True}, json=text)
        data = document(9, stamp.to_bytes(8, "little", signed=True))
        yield "date-value", call("new_from_json", "client.corpus_date_261", {"accepted": True, "bson": data},
                                 json=text, compare=True)


def histories(rows):
    # One program per direction ensures a failure cannot suppress another conversion.
    return [ClientHistory(f'bson-corpus-{r["suite"]}-{r["group"]}-{r["index"]}-{name}', (step,), profile=PROFILE)
            for r in rows for name, step in (*directions(r), *release(r))]
