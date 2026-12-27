"""KMS option semantics, independent of any environment or credential store."""

from dataclasses import replace

from . import key_vault as v
from .terms import Contains, require


PLACEHOLDER = {"$$placeholder": 1}
BAD_LOCAL = {"invalid": 1}
RULE = "client.vault_master_field"
PROVIDERS = ("aws", "azure", "gcp", "kmip", "local")
REQUIRED = {"aws": ("region", "key"), "azure": ("keyVaultEndpoint", "keyName"),
            "gcp": ("projectId", "location", "keyRing", "keyName"), "kmip": ()}
OPTIONAL = {"aws": ("endpoint",), "azure": ("keyVersion",),
            "gcp": ("keyVersion", "endpoint"), "kmip": ("keyId", "endpoint", "delegated")}


def substitute(providers, supplied):
    """Only resolve marked slots. Never create a missing field or unnamed provider."""
    result = {}
    for name, fields in providers.items():
        require(isinstance(fields, dict), "KMS configuration must be a document")
        result[name] = {}
        for field, value in fields.items():
            if type(value) is dict and set(value) == {"$$placeholder"}:
                require(type(value["$$placeholder"]) is int and value == PLACEHOLDER
                        and (name, field) in supplied, "unbound KMS placeholder")
                value = supplied[name, field]
            result[name][field] = value
    return result


def master(provider, options, *, c_driver=False):
    """Validate documented fields. Model the pinned C runner's KMIP omission separately."""
    base = provider.partition(":")[0]
    require(base in PROVIDERS, "unknown KMS provider")
    if base == "local":
        require(options is None, "local does not take a masterKey")
        return {"provider": provider}
    if c_driver and base == "kmip" and options is None:
        options = {}
    require(type(options) is dict and set(REQUIRED[base]) <= options.keys()
            and options.keys() <= set(REQUIRED[base] + OPTIONAL[base]), "invalid masterKey fields")
    for field, value in options.items():
        require(type(value) is (bool if field == "delegated" else str), "invalid masterKey field type")
    return {"provider": provider, **options}


def invalid_local(inputs):
    # This is a separate validation with a configured local provider. It
    # neither configures the original AWS provider nor invokes a remote KMS.
    _, secret = v.fixtures(inputs)
    steps = v.setup([], secret)
    failure = Contains({"events": [], "success": False, "clientEncryptionError": True}, ("id",))
    steps.extend([v.call("datakey_opts_new"), v.call("datakey_opts_set_masterkey", RULE, masterKey=BAD_LOCAL),
                  replace(v.call("create_datakey", RULE, provider="local"), expect=failure),
                  v.call("datakey_opts_destroy"), v.readback({"find": v.COLL, "filter": {}, **v.RC}, [])])
    return v.finish("invalid-local-master", 0, steps)
