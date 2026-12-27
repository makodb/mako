"""The OCSP test matrix for a C client using a private, trusted certificate chain."""

from dataclasses import dataclass

from .client import Call
from .driver_helpers import Program
from .terms import Contains, Kind, ok, require, same_pattern

SUITE = "ocsp"
STAPLED = "ocsp-stapled"
ONLINE = "ocsp-online"
PROFILES = (STAPLED, ONLINE)
ALGORITHMS = ("rsa", "ecdsa")
ISSUERS = ("issuer", "delegate")
MODES = ("default", "tlsInsecure", "tlsAllowInvalidCertificates")


@dataclass(frozen=True)
class Column:
    name: str
    staple: bool
    must_staple: bool
    status: str

    @property
    def online(self):
        return self.status != "unavailable"

    @property
    def rejection(self):
        if self.must_staple and not self.staple:
            return "requiredStaple"
        if self.status == "revoked":
            return "revoked"
        return None


COLUMNS = (
    Column("good_staple", True, True, "good"),
    Column("revoked_staple", True, True, "revoked"),
    Column("good_online", False, False, "good"),
    Column("revoked_online", False, False, "revoked"),
    Column("unavailable", False, False, "unavailable"),
    Column("required_revoked", False, True, "revoked"),
    Column("required_unavailable", False, True, "unavailable"),
)


def program(index, column, algorithm, issuer, mode):
    require(column in COLUMNS and algorithm in ALGORITHMS and mode in MODES and
            issuer in (ISSUERS if column.online else ("none",)), "registered OCSP case")
    prefix = "_".join(("ocsp", column.name, algorithm, issuer))
    fixture = {"algorithm": algorithm, "signer": issuer, "status": column.status,
               "mustStaple": column.must_staple, "mode": mode}
    req = {"api": "mongoc_database_command_simple", "database": "admin", "command": {"ping": 1},
           "ocspFixture": fixture}
    reason = column.rejection if mode == "default" else None
    direct = mode == "default" and column.online and not column.staple and not column.must_staple
    fields = {"stapledStatus": column.status if column.staple else None, "statusServed": direct,
              "success": reason is None}
    if reason is None:
        fields.update(events=[{"name": "ping", "database": "admin", "command": Contains({"ping": 1})}], reply=ok())
    else:
        fields.update(events=[], error=Contains({"selectionFailure": True, "message": Kind.NONEMPTY,
                                                "requiredStaple": reason == "requiredStaple",
                                                "revoked": reason == "revoked"}))
    rule = "client.ocsp_" + (column.name if mode == "default" else "configured")
    step = Call((rule,), "ping", req, Contains(fields, ("error",) if reason is None else ()))
    return Program(prefix + "_" + mode, (step,), STAPLED if column.staple else ONLINE, SUITE, index)


def histories():
    inputs = ((column, algorithm, signer, mode) for column in COLUMNS
              for algorithm in ALGORITHMS for signer in (ISSUERS if column.online else ("none",))
              for mode in MODES)
    return [program(i, *item) for i, item in enumerate(inputs)]


def registered(plan):
    return (type(plan) is Program and type(plan.index) is int and 0 <= plan.index < 72
            and same_pattern(plan, histories()[plan.index]))
