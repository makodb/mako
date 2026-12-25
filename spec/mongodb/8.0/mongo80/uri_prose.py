"""Connection-string prose with the two public sentinel strings only."""

from dataclasses import replace

from .client import ClientHistory
from .uri_parser import PROFILE, call


SUITE = "uri-prose"
USER = "SENTINELuser5678"
PASSWORD = "SENTINELpassword1234"
URI = f"mongodb://{USER}:{PASSWORD}@localhost:27017/db"
BAD_PORT = URI.replace(":27017", ":99999")
PORT_ERROR = ("Invalid host specifier: Invalid host specifier: "
              "Invalid port string: Port number is out-of-range for a 16-bit integer")
UNKNOWN = ("Unsupported value for authMechanism: must be one of "
           "['MONGODB-OIDC', 'SCRAM-SHA-1', 'SCRAM-SHA-256', 'PLAIN', 'MONGODB-X509', 'GSSAPI', 'MONGODB-AWS']")


def program(name, *steps):
    return ClientHistory("uri_prose_" + name, steps, profile=PROFILE)


def constructor(api, rule, text, *, error=None, warning=None):
    diagnostics = []
    fields = {}
    if api == "uri_new_with_error":
        fields["hasError"] = error is not None
        if error is not None:
            fields.update(invalidArgument=True, message=error)
    elif error is not None:
        warning = "Error parsing URI: '" + error + "'"
    if warning is not None:
        diagnostics.append({"level": "warning", "text": warning})
    return call(api, rule, inputs={"uri": text, "inspectDiagnostics": True}, success=error is None,
                warned=warning is not None, diagnostics=diagnostics, **fields)


def dispose():
    return call("uri_destroy", "sentinel")


def reject(name, rule, text, error, client=False):
    calls = ["uri_new_with_error", "uri_new"]
    if client:
        calls.append("client_new")
    return program(name, *(constructor(api, rule, text, error=error) for api in calls))


def histories():
    raw = call("uri_get_string", "sentinel", inputs={"matchesOriginal": URI}, original=True)
    raw = replace(raw, expect=replace(raw.expect, absent=(*raw.expect.absent, "value")))
    result = [
        program("client", constructor("client_new", "sentinel", URI),
                call("client_get_uri", "sentinel"), raw, call("client_destroy", "sentinel")),
        program("parser", constructor("uri_new_with_error", "sentinel", URI), raw, dispose()),
        reject("port", "unparsed", BAD_PORT, PORT_ERROR, client=True),
    ]
    for spelling in ("sCrAm-sHa-256", "PlAiN", "gSsApi"):
        text = "mongodb://localhost/db?authMechanism=" + spelling
        error = "'" + spelling.upper() + "' authentication mechanism requires a username"
        result.append(reject(spelling.lower(), "canonical_diagnostic", text, error))
    result.append(reject("unknown", "canonical_diagnostic", URI + "?authMechanism=" + PASSWORD, UNKNOWN))
    # The C two-argument mlib_i32_parse infers base 8 for a leading
    # zero. 052 parses as 42, but 091 is not an integer in that base.
    for name, number in (("zeros", "-00052"), ("encoded", "-%34%32"), ("octal", "-00091")):
        text = URI + "?maxAdaptiveRetries=" + number
        warning = ('Unsupported value for "maxadaptiveretries": expected an integer' if name == "octal" else
                   'Invalid "maxadaptiveretries" of -42: must be a non-negative integer')
        result.append(program(name, constructor("uri_new_with_error", "integer_diagnostic", text,
                                                warning=warning), dispose()))
    for name, number in (("text", PASSWORD), ("overflow", "9999999999999")):
        text = URI + "?serverSelectionTimeoutMS=" + number
        result.append(reject(name, "integer_diagnostic", text, 'Unsupported value for "serverselectiontimeoutms"'))
    for name, prefix in (("first", ""), ("later", "appName=X%20Y&")):
        text = URI + "?" + prefix + USER + "=0009876"
        result.append(program(name, constructor("uri_new_with_error", "integer_diagnostic", text,
                              warning="Unsupported URI option at query position " + str(len(prefix))), dispose()))
    return result
