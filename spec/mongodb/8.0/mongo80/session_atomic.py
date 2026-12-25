"""Session options appended to atomic update, replacement and removal calls."""

from . import session_methods as methods, stable_client
from .atomic_client import AtomicClient
from .session_client import SessionClient
from .terms import same_pattern


SUITE = "session-atomic"
PREFIX = "driver-session_atomic_"
PAIR = "client.session_atomic_pair"
CHANGES = {
    "findOneAndUpdate": {"update": {"$inc": {"value": 1}}, "returnDocument": "After"},
    "findOneAndReplace": {"replacement": {"updated": True}},
    "findOneAndDelete": {},
}


class AtomicSessions(SessionClient, AtomicClient):
    """Use the same session decoration on all three findAndModify paths."""


def history(method):
    c = AtomicSessions("session_atomic_" + method)
    c.insert([{"_id": 1, "value": 10}, {"_id": 2, "value": 20}], many=True)

    def change(index):
        c.modify(method, {"filter": {"_id": index}, **CHANGES[method]})

    methods.exercise(c, change, "mongoc_collection_find_and_modify_with_opts", PAIR)
    c.find({}, sort={"_id": 1})
    return next(stable_client.ordinary([c.finish()]))


def histories():
    for method in CHANGES:
        yield history(method)


def registered(plan):
    method = plan.name.removeprefix(PREFIX)
    return method in CHANGES and same_pattern(history(method), plan)
