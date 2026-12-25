"""Synthetic parser inputs only. No client is created from these URIs."""

from .terms import MessageWording, TextIncludes
from .uri_parser import call, getter

MARK = "EXAMPLEmarker42"
DOT = 'invalid: contains "."'
BASE = "mongodb://localhost:27017/"
DIAG = "inspectDiagnostics"


def names(program, new, destroy):
    for tag, value, fragment in (("literal", "db.bad", "disallowed characters"),
                                 ("escaped", "db%2Ebad", "disallowed characters"),
                                 ("zero", "db%00bad", "cannot contain NUL characters")):
        yield program("path_" + tag, call("uri_new_with_error", "path_reason", success=False,
                                          inputs={"uri": BASE + value, DIAG: True}, hasError=True,
                                          invalidArgument=True, diagnostics=[], message=TextIncludes((fragment,))))
    wording = MessageWording(DOT, MARK)
    for tag, value in (("literal", MARK + ".bad"), ("escaped", MARK + "%2Ebad")):
        inputs = {"uri": BASE + "?authSource=" + value, DIAG: True}
        yield program("source_" + tag, call("uri_new_with_error", "source_reason", success=False,
                                            inputs=inputs, hasError=True, invalidArgument=True, diagnostics=[], message=wording))
        yield program("warning_" + tag, call("uri_new", "source_warning", success=False, inputs=inputs,
                                             warned=True, diagnostics=[{"level": "warning", "text": wording}]))
    yield program("source_username", call("uri_new_with_error", "source_reason", success=False,
                                           inputs={"uri": "mongodb://example:example@localhost/?authSource="
                                                   + MARK + ".bad", DIAG: True}, hasError=True,
                                           invalidArgument=True, diagnostics=[], message=wording))
    for key, bad, good in (("database", "db.bad", "db"), ("auth_source", MARK + ".bad", "$external")):
        rule = "name_set"
        reason = wording if key == "auth_source" else TextIncludes((DOT,))
        yield program("set_" + key, new(BASE),
                      call("uri_set_" + key, rule, success=False, inputs={"value": bad, DIAG: True},
                           diagnostics=[{"level": "error", "text": reason}]),
                      getter(key, rule, None if key == "database" else "admin"),
                      call("uri_set_" + key, rule, inputs={"value": good, DIAG: True}, diagnostics=[]),
                      getter(key, rule, good), destroy())
