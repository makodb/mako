"""Common connectivity assertions from the SFP test specification.

This suite exercises the public client behavior with local TLS and a
transparent loopback relay. Atlas infrastructure is a separate prerequisite.
"""

from . import certificate_users, replica, scram_prose
from .driver_helpers import Program
from .pool_events import Check
from .terms import require


SUITE = "sfp-connectivity"
PROFILE = replica.AUTH_MATRIX
SCRAM = scram_prose.SHA256
X509 = certificate_users.MECHANISM
ANON = "anonymous"
METHODS = (ANON, SCRAM, X509)
MODES = ("baseline", "zlib", "api")
DB = "connectivity"
USER = "localApplication"
COMMON = ("ping", "connectionStatus")
READ_WRITE = ("insert", "find")
IDENTITY = {ANON: "client.proxy_anonymous", SCRAM: "client.proxy_scram", X509: "client.proxy_x509"}
VERSION = "client.proxy_version"
ZLIB = "client.proxy_zlib"
CLEANUP = "client.proxy_cleanup"


def program(method, mode):
    require(method in METHODS and mode in MODES and (method != ANON or mode == "baseline"),
            "known authentication and client variation")
    authenticated = method != ANON
    names = (*COMMON, *READ_WRITE) if authenticated else COMMON
    req = {"api": "mongoc_database_command_simple", "method": method, "variant": mode,
           "commands": list(names), "database": DB}
    rules = [IDENTITY[method]]
    result = {"opened": True, "ping": True, "status": True, "users": int(authenticated),
              "identity": True, "commands": list(names), "databases": ["admin", "admin"],
              "versions": ["1" if mode == "api" else "absent"] * len(names), "compressed": mode == "zlib"}
    if authenticated:
        rules.append(CLEANUP)
        result.update(inserted=True, found=True, clean=True)
        result["databases"].extend([DB, DB])
    if mode != "baseline":
        rules.append(ZLIB if mode == "zlib" else VERSION)
    step = Check("connectionStatus", req, tuple(rules), result)
    name = ("anonymous", "scram", "x509")[METHODS.index(method)]
    return Program("sfp-" + name + "-" + mode, (step,), PROFILE, SUITE, 0)


def histories():
    return [program(ANON, "baseline"), *(program(m, v) for m in (SCRAM, X509) for v in MODES)]
