"""Classify command names in libmongocrypt, with no command sent to a database."""

from . import queryable as q
from .client import Call
from .terms import Contains, TextIncludes


API = "mongocrypt_ctx_encrypt_init"
CONTEXTS = frozenset({API, "mongocrypt_ctx_datakey_init", "mongocrypt_ctx_explicit_encrypt_init"})
RULE = "client.command_classification"
NAME = "command-classification"
ERROR = "command not supported for auto encryption: killOp"


def classify(command, result):
    request = {"api": API, "queryable": True, "contextInput": command, "database": q.DB}
    return Call((RULE,), None, request, result)


def history():
    # The library returns the untouched ping when the ready context is
    # finalized. Unsupported commands fail at initialization.
    ping = {"ping": 1}
    ready = Contains({"success": True, "events": [], "state": 5, "shared": False,
                      "finalized": True, "terminal": 6, "output": ping}, ("error",))
    failure = Contains({"success": False, "events": [], "state": 0, "shared": False,
                        "error": Contains({"type": 1, "message": TextIncludes((ERROR,))})},
                       ("output", "finalized", "terminal"))
    return q.finish(NAME, [classify(ping, ready), classify({"killOp": 1, "op": 1234}, failure),
                           classify(ping, ready)])
