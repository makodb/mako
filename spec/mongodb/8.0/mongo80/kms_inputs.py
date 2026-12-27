"""KMS test inputs before a client is constructed.

The legacy format uses empty provider documents to request test values.
Unified tests use field placeholders. The resolved maps in these histories
contain only public sample values and labels. No key operation follows.
"""

from . import key_vault, kms, kms_configuration as config, kms_tls
from .client import Call
from .terms import Contains, require


LEGACY = "client.kms_legacy_map"
DEFER = "client.kms_defer"
NAMED = "client.kms_defer_named"
ACCOUNT = "client.kms_account"
MISSING = "client.kms_omission"
CLOUD = ("aws", "azure", "gcp")
LOCAL = {"key": "a2V5" * 32}
TLS = {"tlsCAFile": "fixture-ca.pem", "tlsCertificateKeyFile": "fixture-client.pem"}


def inputs():
    # A supplied field lookup never reads the host environment.
    data = config.fixed("marked")
    data["aws:name2"] = {name: "second-" + name for name in config.FIELDS["aws"]}
    data["aws:temporary"] = {name: "temporary-" + name for name in (*config.FIELDS["aws"], "sessionToken")}
    return {(k, field): value for k, fields in data.items() for field, value in fields.items()}


def resolve(provider_map, supplied, *, legacy=False):
    """Compile the tested subset of legacy and unified declarations."""
    result, tls = {}, {}
    for provider, doc in provider_map.items():
        base, _, suffix = provider.partition(":")
        require(base in config.FIELDS and type(doc) is dict, "unsupported KMS provider declaration")
        if legacy:
            if provider in (*CLOUD, "kmip"):
                require(not doc, "legacy remote fixture requires an empty map")
                doc = dict.fromkeys(config.FIELDS[provider], kms.PLACEHOLDER)
            else:
                require(provider in ("local", "local:name2") and doc == LOCAL, "legacy local fixture")
        account = base if suffix == "name1" else provider
        if base == "aws" and "sessionToken" in doc and suffix != "name2":
            account = "aws:temporary"
        slots = {(provider, key): supplied[account, key] for key in doc if (account, key) in supplied}
        result.update(kms.substitute({provider: doc}, slots))
        if base == "kmip" and "endpoint" in doc:
            tls[provider] = dict(TLS)
    return result, tls


def examples():
    yield "legacy", LEGACY, {**{k: {} for k in (*CLOUD, "kmip")}, "local": LOCAL, "local:name2": LOCAL}
    yield "unified", DEFER, {k: {} for k in CLOUD}
    for name in CLOUD:
        yield "empty-" + name, NAMED, {name + ":name1": {}}
    aws = dict.fromkeys(config.FIELDS["aws"], kms.PLACEHOLDER)
    yield "accounts", ACCOUNT, {k: aws for k in ("aws", "aws:name1", "aws:name2")}
    yield "temporary", ACCOUNT, {"aws": {**aws, "sessionToken": kms.PLACEHOLDER}}
    yield "mixed", ACCOUNT, {"aws": {**aws, "accessKeyId": "literal"},
                             "kmip:name1": {"endpoint": kms.PLACEHOLDER}}
    yield "omit", MISSING, {"aws": {"accessKeyId": kms.PLACEHOLDER}}


def program(api, label, rule, declaration):
    require(api in (kms_tls.AUTO, kms_tls.EXPLICIT), "registered constructor")
    legacy = rule == LEGACY
    require(not legacy or api == kms_tls.AUTO, "legacy autoEncryptOpts")
    providers, tls = resolve(declaration, inputs(), legacy=legacy)
    request = {"api": api, "kmsSetup": True, "providers": providers, "tls": tls}
    expect = Contains({"success": rule not in (NAMED, MISSING), "events": []})
    step = Call((rule,), None, request, expect)
    kind = "auto" if api == kms_tls.AUTO else "explicit"
    return key_vault.Program(f"kms-input-{kind}-{label}", (step,), key_vault.PROFILE)


def histories():
    for label, rule, declaration in examples():
        for api in (kms_tls.AUTO, kms_tls.EXPLICIT):
            if rule != LEGACY or api == kms_tls.AUTO:
                yield program(api, label, rule, declaration)
