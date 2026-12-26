"""Certificate status policy and observable requests from independent C clients."""

from dataclasses import dataclass, replace

from . import ocsp_prose as ocsp
from .client import Call
from .driver_helpers import Program
from .terms import Contains, ok, require, same_pattern


SUITE = "ocsp-paths"
CASES = ("good", "revoked", "unknown", "intermediate")


@dataclass(frozen=True)
class CertID:
    algorithm: str
    issuer_name_hash: bytes
    issuer_key_hash: bytes
    serial: int


@dataclass(frozen=True)
class Record:
    status: str
    this_update: int
    next_update: int


def cache_after(cache, certificate, response, now):
    """Record an authenticated, conclusive result for its CertID when it is fresher."""
    require(type(certificate) is CertID and type(response) is Record and type(now) is int
            and type(response.this_update) is type(response.next_update) is int
            and response.status in CASES[:3], "expected a typed certificate status")
    result = {key: row for key, row in cache.items() if row.this_update <= now < row.next_update}
    if response.status == "unknown" or not response.this_update <= now < response.next_update:
        return result
    if certificate not in result or response.next_update > result[certificate].next_update:
        result[certificate] = response
    return result


def histories():
    result = []
    for case in CASES:
        chain = case == "intermediate"
        fixture = {"algorithm": "rsa", "signer": "issuer", "mode": "default",
                   "status": "good" if chain else case, "mustStaple": False, "chain": chain}
        request = {"api": "mongoc_database_command_simple", "database": "admin",
                   "command": {"ping": 1}, "ocspFixture": fixture, "secondClient": True}
        if case == "revoked":
            outcome = Contains({"success": False, "events": [],
                                "error": Contains({"selectionFailure": True, "revoked": True,
                                                   "requiredStaple": False})})
        else:
            outcome = Contains({"success": True, "reply": ok(),
                                "events": [{"name": "ping", "database": "admin",
                                            "command": Contains({"ping": 1})}]}, ("error",))
        expected = {"stapledStatus": None, "statusRequests": 2 if case == "unknown" else 1,
                    "intermediateRequests": 0, "crlRequests": 0, "created": True, "pings": [outcome, outcome]}
        call = Call(("client.ocsp_path_" + case,), "ping", request, expected)
        result.append(Program("ocsp_path_" + case, (call,), ocsp.ONLINE, SUITE, len(result)))
    return result


def registered(plan):
    return (type(plan) is Program and type(plan.index) is int and 0 <= plan.index < len(CASES)
            and same_pattern(plan, histories()[plan.index]))


def calls(plan):
    """Send both pings in one driver process with separate clients and a shared trust store."""
    require(registered(plan), "registered certificate path")
    ping, = plan.steps
    create = Call(ping.rules, None, {"api": "mongoc_client_new", "clientSlot": 1}, Contains({"success": True}))
    return replace(plan, steps=(ping, create, replace(ping, request={**ping.request, "clientSlot": 1})))
