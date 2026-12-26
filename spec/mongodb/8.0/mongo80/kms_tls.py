"""KMS TLS constructor contract for the public automatic and explicit C APIs."""

from . import key_vault
from .client import Call, ComparedCall
from .terms import Contains, require


AUTO = "mongoc_client_enable_auto_encryption"
EXPLICIT = "mongoc_client_encryption_new"
ACCEPT = "client.kms_tls_status"
SECURE = "client.kms_tls_secure"
NEED = "client.kms_tls_required"
DIAGNOSTIC = "client.kms_tls_message"
ALLOWLIST = "client.kms_tls_allowlist"
STATUS = "tlsDisableOCSPEndpointCheck"
UNSAFE = ("tlsInsecure", "tlsAllowInvalidCertificates", "tlsAllowInvalidHostnames",
          "tlsDisableCertificateRevocationCheck")
CASES = {"empty": {}, "disable-status": {STATUS: True}, "keep-status": {STATUS.lower(): False},
         "disable": {"tls": False}, "enable": {"tls": True}, "strict": {"tlsInsecure": False},
         **{key: {key: True} for key in UNSAFE}}


def outcome(options):
    require(type(options) is dict and len(options) <= 1 and all(
        type(v) is bool and k in (*UNSAFE, STATUS, STATUS.lower(), "tls") for k, v in options.items()),
        "fixed boolean KMS constructor input")
    if not options or next(iter(options)).lower() == STATUS.lower():
        return ACCEPT, Contains({"success": True, "insecure": False, "tlsRequired": False,
                                 "invalid": False, "events": []})
    if options.get("tls") is False:
        return NEED, Contains({"success": False, "tlsRequired": True, "events": []})
    rule = SECURE if next(iter(options)) in UNSAFE and next(iter(options.values())) else ALLOWLIST
    return rule, prohibited()


def prohibited():
    return Contains({"success": False, "insecure": True, "invalid": True, "events": []})


def program(api, provider, case):
    require(api in (AUTO, EXPLICIT) and provider in ("kmip", "kmip:named") and case in CASES,
            "registered KMS constructor")
    opts = CASES[case]
    rule, expected = outcome(opts)
    req = {"api": api, "kmsTLS": True, "provider": provider, "options": dict(opts)}
    call = Call((rule,), None, req, expected)
    if rule == NEED:
        call = ComparedCall.alongside(call, DIAGNOSTIC, prohibited())
    tag = "auto" if api == AUTO else "explicit"
    label = "named" if ":" in provider else "base"
    return key_vault.Program(f"kms-tls-{tag}-{label}-{case}", (call,), key_vault.PROFILE)


def histories():
    for api in (AUTO, EXPLICIT):
        for provider in ("kmip", "kmip:named"):
            for case in CASES:
                if provider == "kmip" or case in ("disable-status", "disable", "tlsInsecure"):
                    yield program(api, provider, case)
