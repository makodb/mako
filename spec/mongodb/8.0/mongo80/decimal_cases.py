"""Bit-for-bit Decimal128 preservation across each transport and restart."""

from dataclasses import replace

from .client import Client
from .decimal128 import NAN, SIGN, parse
from .model import Model
from .terms import Decimal128, Long


def samples():
    text = ("0", "-0", "0.0000", "2.50", "2.5", "1E-6176", "-7E+6144",
            "1234567890123456789012345678901234", "-Infinity", "Infinity", "NaN")
    decimals = [parse(s) for s in text] + [Decimal128(SIGN | NAN | 0x12)]
    values = decimals + [7, Long(7), 7.0, "2.5", None]
    return [{"_id": i, "v": value} for i, value in enumerate(values, 1)]


def add_rule(history, rule):
    return replace(history, steps=tuple(replace(step, rules=(*step.rules, rule)) for step in history.steps))


def roundtrip(reopen=False):
    m = Model("decimal_restart" if reopen else "decimal_wire", "decimal_journal" if reopen else "decimals")
    opts = {"writeConcern": {"w": 1, "j": True}} if reopen else {}
    m.issue({"insert": m.collection, "documents": samples(), **opts}, sequence="documents")
    m.issue({"find": m.collection, "sort": {"_id": 1}}, reopen_before=reopen)
    for name in ("decimal", "number"):
        m.issue({"find": m.collection, "filter": {"v": {"$type": name}}, "sort": {"_id": 1}})
    return add_rule(m.finish(), "wire.decimal")


def client():
    c = Client("decimal128")
    c.insert(samples(), many=True)
    c.find({}, sort={"_id": 1}, batchSize=5)
    c.find({"v": {"$type": "decimal"}}, sort={"_id": 1})
    return add_rule(c.finish(), "client.decimal")
