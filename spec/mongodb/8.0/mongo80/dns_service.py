"""Service label validation separate from DNS lookup and host suffix checks."""

from .client import ClientHistory
from .terms import TextIncludes
from .uri_parser import PROFILE, call, getter


PREFIX = "dns_srv_service_"
SERVICE = "srv_service_name"
WARNING = "srv_service_warning"
ERROR = "srv_service_261"
SCHEME = "srv_service_scheme"
VALUES = ("a", "M", "1b2", "db-1", "a" * 15, "a" * 16, "A" * 62,
          "", "7", "2-3", "-db", "db-", "db--1", "db_1", "a" * 63)


def allowed(value):
    return (1 <= len(value) <= 62 and value.isascii() and any(c.isalpha() for c in value)
            and all(c.isalnum() or c == "-" for c in value)
            and not value.startswith("-") and not value.endswith("-") and "--" not in value)


def histories():
    service = "cluster.example.test"
    for index, value in enumerate(VALUES):
        name = PREFIX + str(index)
        uri = "mongodb+srv://" + service + "/?srvServiceName=" + value
        args = {"uri": uri, "inspectDiagnostics": True}
        if allowed(value):
            start = call("uri_new_with_error", SERVICE, inputs=args, hasError=False, warned=False, diagnostics=[])
            yield ClientHistory(name, (start, getter("srv_service_name", SERVICE, value),
                                       getter("srv_hostname", SERVICE, service),
                                       call("uri_destroy", SERVICE)), profile=PROFILE)
            continue
        # Keep the generic invalid-value rule and C's early rejection
        # separate, using exactly the same one-call parser input.
        warn = call("uri_new_with_error", WARNING, inputs=args, warned=True, hasError=False)
        failure = call("uri_new_with_error", ERROR, inputs=args, success=False, hasError=True, invalidArgument=True,
                       message=TextIncludes(("Unsupported value", "srvservicename")), diagnostics=[], warned=False)
        yield ClientHistory(name, (warn,), profile=PROFILE)
        yield ClientHistory(name + "_261", (failure,), profile=PROFILE)

    for key, value in (("srvServiceName", "valid"), ("srvMaxHosts", "0"), ("srvAllowedHostsSuffix", "example.test")):
        uri = "mongodb://" + service + "/?" + key + "=" + value
        error = call("uri_new_with_error", SCHEME, inputs={"uri": uri, "inspectDiagnostics": True},
                     success=False, invalidArgument=True, hasError=True, warned=False, diagnostics=[],
                     message=TextIncludes((key.lower(), "non-SRV URI")))
        yield ClientHistory(PREFIX + "standard_" + key.lower(), (error,), profile=PROFILE)
