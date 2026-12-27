"""The URI disclosure corpus constrains messages on both parse outcomes."""

from .client import Call, ClientHistory
from .terms import Contains, Diagnostic, Elements, OneOf, require
from .uri_parser import PROFILE


SUITE = "uri-disclosure"
RULE = "client.uri_disclosure"
INPUT = "client.uri_diagnostic_input"
SENSITIVE = "client.uri_sensitive_options"
OPTION_KEYS = ("proxyUsername", "proxyPassword", "tlsCertificateKeyFilePassword",
               "sslClientCertificateKeyPassword")


def sensitive():
    """Use synthetic sentinels for the three specified values and the C alias."""
    sentinel = "SENTINELoption7632"
    encoded = "".join(f"%{ord(c):02X}" for c in sentinel)
    for key in OPTION_KEYS:
        for form, value in (("plain", sentinel), ("encoded", encoded)):
            for suffix, tail in (("alone", ""), ("invalid", "&missingEquals")):
                text = f"mongodb://localhost/?{key}={value}" + tail
                row = {"kind": "sensitive", "index": 0, "uri": text, "exclude": [sentinel, encoded]}
                name = "_".join(("uri_disclosure", key.lower(), form, suffix))
                yield program(name, SENSITIVE, row)


def parse(api, rule, row):
    clean = Diagnostic(tuple(row["exclude"]))
    logs = {"level": OneOf(("warning", "error", "other")), "text": clean}
    accepted = {"accepted": True, "diagnostics": Elements(logs)}
    # Client construction only follows a rejected parse. Capture its
    # warning in addition to the original error in the same observation.
    rejected = {"accepted": False, "diagnostics": Elements(logs, 1, some={"level": "warning", "text": clean})}
    if api == "mongoc_uri_new_with_error":
        rejected.update(message=clean, hasError=True, clientAccepted=False)
    request = {"api": api, "uri": row["uri"]}
    return Call((rule,), None, request, Contains({"events": [], "result": OneOf((accepted, rejected))}))


def program(name, rule, row):
    def trace(toggle):
        return Call((rule,), None, {"api": "mongoc_log_trace_" + toggle}, Contains({"events": [], "success": True}))

    calls = (trace("enable"), parse("mongoc_uri_new_with_error", rule, row),
             parse("mongoc_uri_new", rule, row), trace("disable"))
    return ClientHistory(name, calls, profile=PROFILE)


def histories(rows):
    plans = []
    for row in rows:
        require(row["kind"] in ("sentinel", "input", "argument") and row["uri"]
                and type(row["index"]) is int and row["index"] >= 0, "registered disclosure input")
        rule = RULE if row["kind"] == "sentinel" else INPUT

        name = "uri_disclosure_" + row["kind"] + "_" + str(row["index"])
        plans.append(program(name, rule, row))
    return plans


def registered(rows):
    return [*histories(rows), *sensitive()]
