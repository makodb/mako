"""Typed URI diagnostics and positions from the C release tests."""

from .client import ClientHistory
from .terms import Elements, Kind, MessageWording, OmitSpelling, OneOf, TextIncludes, require
from .uri_parser import PROFILE, call, getter


SUITE = "uri-typed"
TYPED = "typed_message"
ORIGINAL = "original_mechanism"
POSITION = "diagnostic_position"


def program(name, *steps):
    return ClientHistory("uri_typed_" + name, steps, profile=PROFILE)


def input_uri(text):
    return {"uri": text, "inspectDiagnostics": True}


def typed(row):
    text = row["uri"]
    expected = row["fragment"]
    excluded = row["exclude"]
    require(excluded in text, "original spelling")
    phrase = MessageWording(expected, excluded)
    logs = {"level": OneOf(("warning", "error", "other")), "text": OmitSpelling(excluded)}
    first = call("uri_new_with_error", TYPED, inputs=input_uri(text), success=False,
                 invalidArgument=True, hasError=True, message=phrase, diagnostics=Elements(logs))
    second = call("uri_new", TYPED, inputs=input_uri(text), success=False, warned=True,
                  diagnostics=Elements(logs, 1, some={"level": "warning", "text": phrase}))
    return program("reject_" + str(row["index"]), first, second)


def warning(row):
    text = row["uri"]
    position = row["kind"] == "position"
    rule = POSITION if position else TYPED
    conflict = position and "SSL=" in text
    if position and not conflict:
        # Count characters before unescaping. Include the query separator
        # between options but exclude the leading question mark.
        at = len(text.split("?")[1].split("unknown=")[0])
        require(row["fragment"] == "query position " + str(at), "fixture query offset")
    logs = Elements({"level": Kind.NONEMPTY, "text": Kind.NONEMPTY}, 1,
                    some={"level": "warning", "text": TextIncludes((row["fragment"],))})
    first = call("uri_new", rule, inputs=input_uri(text), success=not conflict, warned=True, diagnostics=logs)
    after = [] if conflict else [call("uri_destroy", rule)]
    return program(row["kind"] + "_" + str(row["index"]), first, *after)


def histories(rows):
    plans = [typed(r) if r["kind"] == "typed" else warning(r) for r in rows]
    prefix = "mongodb://user:pass@localhost/?authMechanism="
    name = "sCrAm-ShA-256"
    plans.append(program("preserved",
                         call("uri_new_with_error", ORIGINAL, inputs=input_uri(prefix + name),
                              hasError=False, warned=False, diagnostics=[]),
                         getter("auth_mechanism", ORIGINAL, name),
                         call("uri_destroy", ORIGINAL)))
    invalid = input_uri("mongodb://localhost/?appname=x&missingEquals")
    plans.append(program("missing_equals", call("uri_new_with_error", POSITION, success=False, inputs=invalid,
                                               hasError=True, invalidArgument=True,
                                               message=MessageWording("query position 10", "missingEquals"))))
    return plans
