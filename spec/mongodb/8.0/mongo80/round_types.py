"""Check the manual's BSON type obligation independently of the rounded number."""

from dataclasses import replace

from .client import ComparedCall
from .terms import Kind, Long, SourceReview, require


WIRE = "places.overflow_value"
TYPE = "places.overflow_type"
CLIENT = "client.overflow_value"
CLIENT_TYPE = "client.overflow_type"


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


def envelope(rows, reply):
    cursor = reply.fields["cursor"]
    batch = width(rows, cursor.fields["firstBatch"])
    if batch is None:
        return None
    cursor = replace(cursor, fields={**cursor.fields, "firstBatch": batch})
    return replace(reply, fields={**reply.fields, "cursor": cursor})


def compare(step, rows):
    alternative = envelope(rows, step.expect)
    if alternative is None:
        return step
    require(step.command == "aggregate" and step.review is None, "one independent result check")
    return replace(step, rules=(*step.rules, WIRE), review=SourceReview(TYPE, alternative))


def monitored(call, rows):
    fields = call.expect.fields
    if "reply" in fields:
        key, alternate = "reply", envelope(rows, fields["reply"])
    else:
        key, alternate = "rows", width(rows, fields["rows"])
    if alternate is None:
        return call
    primary = replace(call, rules=(*call.rules, CLIENT))
    other = replace(call.expect, fields={**fields, key: alternate})
    return ComparedCall.alongside(primary, CLIENT_TYPE, other)
