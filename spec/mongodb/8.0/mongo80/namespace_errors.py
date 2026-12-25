"""Rejections of empty and NUL-containing collection names on the wire and in C."""

from . import option_pairs, stable_client
from .histories import read_all
from .model import Model
from .operator_trials import WIRE, failure
from .terms import Long, Step

PREFIX = "bad_namespace_"
READ = "namespace.read"
WRITE = "namespace.write"
PLAN = "namespace.explain"
CLIENT = "client.name_command"
NAMES = ("", "\0", "a\0b")


def ordinary(name):
    yield READ, "aggregate", {"aggregate": name, "pipeline": [], "cursor": {}}
    yield READ, "count", {"count": name}
    yield READ, "distinct", {"distinct": name, "key": "a"}
    yield READ, "find", {"find": name}
    yield READ, "getMore", {"getMore": Long(123456), "collection": name}
    yield WRITE, "insert", {"insert": name, "documents": [{"q": {"a": 1}, "u": {"a": 2}}]}
    yield WRITE, "update", {"update": name, "updates": [{"q": {"a": 1}, "u": {"a": 2}}]}
    yield WRITE, "delete", {"delete": name, "deletes": [{"q": {"a": 1}, "limit": 1}]}
    yield WRITE, "findAndModify", {"findAndModify": name, "update": {"a": 2}}


def cases(name):
    yield from ordinary(name)
    yield PLAN, "inline", {"aggregate": name, "pipeline": [], "explain": True}
    for _, tag, inner in ordinary(name):
        if tag not in ("aggregate", "insert", "getMore"):
            yield PLAN, "explain_" + tag, {"explain": inner}


def build(rule, tag, commands, *, driver):
    label = PREFIX + tag
    # A truncated "a\0b" would silently target the populated "a".
    db = ("c_" if driver else "w_") + label
    m = Model(label, "a", db)
    m.issue({"insert": "a", "documents": [{"_id": 1, "a": 1}]})
    for command in commands:
        m.steps.append(Step((*WIRE, rule), {**command, "$db": db}, failure((73, 26))))
        read_all(m)
    plan = m.finish()
    return option_pairs.monitored(plan, CLIENT) if driver else plan


def histories(*, driver):
    for rows in zip(*(cases(name) for name in NAMES), strict=True):
        rule, tag, _ = rows[0]
        assert all(r == rule and t == tag for r, t, _ in rows)
        yield build(rule, tag, [cmd for _, _, cmd in rows], driver=driver)


def selected(driver):
    plans = histories(driver=driver)
    return list(stable_client.ordinary(plans) if driver else plans)
