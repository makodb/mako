"""Check BSON type obligations independently of the rounded number."""

from dataclasses import replace

from .client import ComparedCall
from .terms import Decimal128, Kind, Long, SourceReview, require


WIRE = "places.overflow_value"
TYPE = "places.overflow_type"
CLIENT = "client.overflow_value"
CLIENT_TYPE = "client.overflow_type"
DIRECTED = "directed.returned_value"
DIRECTED_TYPE = "directed.returned_type"
DIRECTED_C = "client.directed_value"
DIRECTED_C_TYPE = "client.directed_type"


def outside(row):
    """Nearest integer multiple using exact quotient, remainder and even ties."""
    n, place = row["v"], row["p"]
    if type(n) is not int or type(place) is not int or not -20 < place < 0:
        return None
    unit = 10 ** -place
    q, r = divmod(abs(n), unit)
    up = 2 * r > unit or (2 * r == unit and q % 2)
    target = (q + int(up)) * unit * (-1 if n < 0 else 1)
    if -(2 ** 31) <= target < 2 ** 31:
        return None
    return target


def width(rows, batch):
    sources = {row["_id"]: row for row in rows}
    require(len(sources) == len(rows), "one stored input per key")
    changed = False
    alternative = []
    for row in batch:
        overflow = outside(sources[row["_id"]])
        if overflow is None:
            alternative.append(row)
            continue
        require(type(row["rounded"]) is Long and row["rounded"] == overflow,
                "check exact widening before the independent width test")
        changed = True
        alternative.append({**row, "rounded": Kind.INT32})
    return alternative if changed else None


def directed_types(rows, batch):
    """One ceil or floor per result. Obtain the tag from the stored operand."""
    sources = {row["_id"]: row["v"] for row in rows}
    require(len(sources) == len(rows) and batch, "nonempty directed projection")
    alternative = []
    for row in batch:
        field, = row.keys() - {"_id"}
        require(field in ("ceiling", "floor", "result"), "one directed calculation")
        operand = sources[row["_id"]]
        require(type(operand) in (float, Decimal128) and type(operand) is type(row[field]),
                "original directed prediction uses the input type")
        tag = Kind.DOUBLE if type(operand) is float else Kind.DECIMAL128
        alternative.append({"_id": row["_id"], field: tag})
    return alternative


def envelope(rows, reply, prediction):
    cursor = reply.fields["cursor"]
    batch = prediction(rows, cursor.fields["firstBatch"])
    if batch is None:
        return None
    cursor = replace(cursor, fields={**cursor.fields, "firstBatch": batch})
    return replace(reply, fields={**reply.fields, "cursor": cursor})


def compare(step, rows, *, directed=False):
    prediction, rule, other = (directed_types, DIRECTED, DIRECTED_TYPE) if directed else (width, WIRE, TYPE)
    alternative = envelope(rows, step.expect, prediction)
    if alternative is None:
        return step
    require(step.command == "aggregate" and step.review is None, "one independent result check")
    return replace(step, rules=(*step.rules, rule), review=SourceReview(other, alternative))


def monitored(call, rows, *, directed=False):
    prediction, rule, other_rule = ((directed_types, DIRECTED_C, DIRECTED_C_TYPE) if directed
                                    else (width, CLIENT, CLIENT_TYPE))
    fields = call.expect.fields
    if "reply" in fields:
        key, alternate = "reply", envelope(rows, fields["reply"], prediction)
    else:
        key, alternate = "rows", prediction(rows, fields["rows"])
    if alternate is None:
        return call
    primary = replace(call, rules=(*call.rules, rule))
    other = replace(call.expect, fields={**fields, key: alternate})
    return ComparedCall.alongside(primary, other_rule, other)
