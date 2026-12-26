"""Decimal128 text construction, formatting and independent aggregation conversion."""

from dataclasses import replace
from json import loads

from . import aggregate_cases, conversions, decimal128, stable_client
from .bson_time import PROFILE, call
from .client import Client, ClientHistory
from .terms import Decimal128, require


PARSE = "client.decimal_construct"
REJECT = "client.decimal_invalid"
RENDER = "client.decimal_format"
NONCANONICAL = "client.decimal_noncanonical"
PUBLISHED = "client.decimal_noncanonical_261"
LENGTH = "client.decimal_length"
RELEASE = "client.decimal_length_261"
BATCH = 32


def sources(rows):
    """Keep each original occurrence, including alternate spellings of the same number."""
    for row in rows:
        if row["type"] != "0x13":
            continue
        if row["group"] == "parseErrors":
            yield row["suite"], "invalid", row["string"]
            continue
        require(row["group"] == "valid", "decimal corpus group")
        for form in ("canonical", "degenerate"):
            if form + "_extjson" in row:
                value = loads(row[form + "_extjson"])["d"]["$numberDecimal"]
                yield row["suite"], form, value


def documents(rows):
    """Recover all 128 bits, including a payload or sign that NaN formatting loses."""
    for row in rows:
        if row["type"] != "0x13" or row["group"] != "valid":
            continue
        for field in ("canonical_bson", "degenerate_bson"):
            if field in row:
                doc = bytes.fromhex(row[field])
                require(len(doc) == 24 and doc[:7] == bytes.fromhex("18000000136400") and doc[-1] == 0,
                        "one Decimal128 field named d")
                yield row["suite"], field, Decimal128(int.from_bytes(doc[7:23], "little"))


def outcome(text):
    try:
        return {"accepted": True, "number": decimal128.parse(text)}
    except decimal128.InvalidDecimal:
        return {"accepted": False, "number": Decimal128(decimal128.NAN)}


def groups(items):
    grouped = {}
    for suite, group, value in items:
        grouped.setdefault((suite, group), []).append(value)
    for (suite, group), values in grouped.items():
        for i in range(0, len(values), BATCH):
            yield f"{suite}-{group}-{i // BATCH}", group, values[i:i + BATCH]


def construct(text, group):
    expected = outcome(text)
    require(text.isascii() and "\0" not in text and expected["accepted"] == (group != "invalid"),
            "consistent corpus string profile")
    rule = PARSE if expected["accepted"] else REJECT
    yield call("decimal128_from_string", rule, expected, text=text)
    for size in (-1, len(text)):
        yield call("decimal128_from_string_w_len", rule, expected, text=text, size=size)


# Every input is an ordinary NUL-terminated ASCII string with a shorter byte count.
# A separate interpretation accounts for reading an exponent or special spelling
# as part of the complete string. The suffix is always present and accessible.
PREFIXES = (
    ("quantum", "12.500", 4), ("units", "-1.20 kg", 5), ("exponent_units", "2e3 kg", 3),
    ("before_exponent", "12E3", 2), ("short_exponent", "1e23", 3),
    ("negative_exponent", "-3e-12", 5), ("partial_exponent", "1E+2", 2),
    ("infinity", "Infinity", 4), ("special_units", "Inf kg", 3), ("nan_units", "NaN kg", 3),
)


def prefixes():
    for label, text, size in PREFIXES:
        require(0 < size < len(text) and text.isascii(), "short ASCII decimal prefix")
        expected = outcome(text[:size])
        alternative = outcome(text)
        name = "decimal-prefix-" + label
        args = {"text": text, "size": size}
        step = call("decimal128_from_string_w_len", LENGTH, expected, **args)
        yield ClientHistory(name, (step,), profile=PROFILE)
        if label not in ("quantum", "units", "exponent_units"):
            require(expected != alternative, "discriminating conversion")
            other = call("decimal128_from_string_w_len", RELEASE, alternative, **args)
            yield ClientHistory(name + "_261", (other,), profile=PROFILE)


def local(rows):
    rows = list(rows)
    for name, group, values in groups(sources(rows)):
        steps = tuple(step for text in values for step in construct(text, group))
        yield ClientHistory("decimal-construct-" + name, steps, profile=PROFILE)
    for name, form, values in groups(documents(rows)):
        label = "decimal-format-" + name
        rule = NONCANONICAL if form == "degenerate_bson" else RENDER
        steps = tuple(call("decimal128_to_string", rule, decimal128.render(value), number=value)
                      for value in values)
        yield ClientHistory(label, steps, profile=PROFILE)
        if form == "degenerate_bson":
            source, = (r for r in rows if r["type"] == "0x13" and "degenerate_bson" in r)
            value, = values
            printed = loads(source["canonical_extjson"])["d"]["$numberDecimal"]
            require(decimal128.render(value) != printed, "the release example disagrees with BID normalization")
            step = call("decimal128_to_string", PUBLISHED, printed, number=value)
            yield ClientHistory(label + "_261", (step,), profile=PROFILE)
    yield from prefixes()


def projected(rows):
    """Where rounding is inexact, contrast two published rounding modes on one reply."""
    other = []
    differs = False
    for row in rows:
        text = row["v"]
        rules = set()
        try:
            value = conversions.cast(text, "decimal", rules)
        except conversions.InvalidConversion:
            value = "invalid"
        if "convert.round_decimal" in rules:
            # Materialize the leading coefficient directly. Discard excess
            # digits without rounding and transfer their places to the power.
            sign, digits, exponent = conversions.decimal_text(text, set()).as_tuple()
            dropped = len(digits) - decimal128.DIGITS
            require(dropped > 0, "inexact finite coefficient")
            leading = "".join(str(i) for i in digits[:decimal128.DIGITS])
            toward = decimal128.parse(("-" if sign else "") + leading + "E" + str(exponent + dropped))
            differs |= toward != value
            value = toward
        other.append({"_id": row["_id"], "value": value})
    return other if differs else None


def projections(rows):
    for label, group, values in groups(sources(rows)):
        if group != "invalid":
            yield label, values
            continue
        # Each invalid constructor input gets its own aggregation verdict.
        for i, value in enumerate(values):
            yield label + "_" + str(i), ["1.00", value]


def histories(rows):
    raw, clients = [], []
    for label, values in projections(rows):
        name = "corpus_" + label.replace("-", "_")
        docs = [{"_id": i, "v": value} for i, value in enumerate(values)]
        cast = {"$convert": {"input": "$v", "to": "decimal", "onError": "invalid"}}
        stages = [{"$sort": {"_id": 1}}, {"$project": {"value": cast}}]
        alt = projected(docs)
        history = aggregate_cases.run(name, docs, [stages])
        if alt is not None:
            history = aggregate_cases.published(history, "convert.truncate_decimal", alt)
        insert, convert, read = history.steps
        convert = replace(convert, rules=(*convert.rules, "convert.decimal_corpus"))
        raw.append(replace(history, steps=(insert, read, convert)))
        c = Client(name)
        c.insert(docs, many=True)
        c.find({}, sort={"_id": 1})
        c.aggregate(stages)
        convert = c.calls[-1]
        c.calls[-1] = replace(convert, rules=(*convert.rules, "client.decimal_corpus"))
        if alt is not None:
            aggregate_cases.compare_aggregate(c, alt, "client.round_decimal", "client.truncate_decimal")
        clients.append(c.finish())
    return raw, list(stable_client.ordinary(clients))
