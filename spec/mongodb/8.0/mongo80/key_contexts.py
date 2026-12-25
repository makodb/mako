"""Provider lookup and the first KMS context for the published data-key requests."""

from . import kms, kms_master, queryable as q
from .client import Call, ComparedCall
from .terms import Contains, Kind, TextIncludes, require


API = "mongocrypt_ctx_datakey_init"
ROUTE = "client.key_context"
HEADER = "client.key_context_base"
UNKNOWN = "client.key_context_missing"
# All identifiers are synthetic. No HTTP messages or key material leave the library.
MASTERS = {
    "aws": {"key": "fixture", "region": "us-east-1"},
    "azure": {"keyVaultEndpoint": "vault.example.test", "keyName": "fixture"},
    "gcp": {"projectId": "p", "location": "global", "keyRing": "r", "keyName": "fixture"},
    "kmip": None,
}
HOSTS = {
    "aws": "kms.us-east-1.amazonaws.com:443",
    "azure": "vault.example.test:443",
    "gcp": "cloudkms.googleapis.com:443",
    "kmip": "localhost:5696",
}


def configuration(base):
    if base == "aws":
        return kms_master.LABELS
    if base in ("azure", "gcp"):
        return kms_master.TOKEN_LABELS
    require(base == "kmip", "one of four providers")
    return {"endpoint": HOSTS[base]}


def options(provider, delegated):
    base = provider.partition(":")[0]
    require(base in MASTERS and provider in (base, base + ":name1"), "published provider")
    require(type(delegated) is bool and (not delegated or provider == "kmip"), "default delegated KMIP")
    return kms.master(provider, {"delegated": True} if delegated else MASTERS[base], c_driver=True)


def route(name, host):
    return Contains({"events": [], "success": True, "state": 4, "provider": name,
                     "providerLength": len(name), "endpoint": host, "needed": Kind.POSITIVE, "more": False},
                    ("error", "key", "output"))


def history(provider, delegated=False):
    master = options(provider, delegated)
    base = provider.partition(":")[0]
    request = {"api": API, "queryable": True, "providers": {provider: configuration(base)}, "master": master}
    ready = Call((ROUTE,), None, request, route(provider, HOSTS[base]))
    if provider != base:
        ready = ComparedCall.alongside(ready, HEADER, route(base, HOSTS[base]))
    missing = base if provider != base else base + ":name1"
    wrong = {**request, "master": {**master, "provider": missing}}
    failure = Contains({"events": [], "success": False, "state": 0,
                        "error": Contains({"type": 1, "message": TextIncludes(
                            ("requested kms provider not configured: `" + missing + "`",))})},
                       ("provider", "providerLength", "endpoint", "needed", "more", "key", "output"))
    rejected = Call((UNKNOWN,), None, wrong, failure)
    label = provider.replace(":", "-") + ("-delegated" if delegated else "")
    return q.finish("key-context-" + label, [ready, rejected])


def histories():
    for suffix in ("", ":name1"):
        for base in MASTERS:
            yield history(base + suffix)
    yield history("kmip", True)
