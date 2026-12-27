"""Provider documents accepted by the explicit constructor with no key operation."""

from dataclasses import replace

from . import key_vault as v, kms, queryable as q
from .terms import Contains, Kind, TextIncludes, require


CONFIG = "client.kms_constructor"
REJECT = "client.kms_prerequisites"
CASES = ("literal", "mixed", "marked")
MISSING = ("client", "namespace", "providers")
FIELDS = {"aws": ("accessKeyId", "secretAccessKey"), "azure": ("tenantId", "clientId", "clientSecret"),
          "gcp": ("email", "privateKey"), "kmip": ("endpoint",), "local": ("key",)}


def declared(mode):
    require(mode in CASES, "published provider shape")
    if mode == "literal":
        fields = {k: {name: name for name in names} for k, names in FIELDS.items()}
        fields["local"]["key"] = "a2V5" * 32
        fields["gcp"]["privateKey"] = "cHJpdmF0ZUtleQo="
        return fields
    if mode == "mixed":
        return {k: {name: kms.PLACEHOLDER if i else name for i, name in enumerate(FIELDS[k])}
                for k in ("aws", "azure", "gcp")}
    return {k: dict.fromkeys(names, kms.PLACEHOLDER) for k, names in FIELDS.items()}


def fixed(mode):
    """Use the public sample data for binary fields and distinct labels for text slots."""
    literals = declared("literal")
    slots = {(k, name): "fixture-" + name for k, fields in FIELDS.items() for name in fields}
    for k, name in (("gcp", "privateKey"), ("local", "key")):
        slots[k, name] = literals[k][name]
    slots["kmip", "endpoint"] = "127.0.0.1:1"
    return kms.substitute(declared(mode), slots)


def program(mode, missing=None):
    require(missing is None or mode == "literal" and missing in MISSING, "single omission")
    rule = REJECT if missing else CONFIG

    def call(method, **kwargs):
        return v.call(method, rule, clientSlot=1, **kwargs)

    steps = [q.plain(), call("opts_new")]
    if missing != "client":
        steps.append(call("opts_set_keyvault_client"))
    if missing != "namespace":
        steps.append(call("opts_set_keyvault_namespace", database=v.DB, collection=v.COLL))
    if missing != "providers":
        def option(api, **kwargs):
            return q.call(rule, api, plain=True, vault=True, connectOption=True, **kwargs)

        steps.extend([option("mongoc_kms_connect_callback_new_with_user_data", behavior="silent"),
                      option(v.PREFIX + "opts_set_kms_connect_callback"),
                      option("mongoc_kms_connect_callback_destroy"),
                      call("opts_set_kms_providers", providers=fixed(mode), constructorOnly=True)])
    if missing:
        message = ("KMS providers option required" if missing == "providers"
                   else "Key vault client and namespace option required")
        expected = Contains({"success": False, "events": [], "invalidEncryptionArgument": True,
                             "error": Kind.POSITIVE, "message": TextIncludes((message,))})
        steps.append(replace(call("new", observeConstructorError=True), expect=expected))
    else:
        steps.append(call("new"))
    final = {} if missing == "providers" else {"observeConnection": True, "expect": {"kmsCalls": []}}
    if missing:
        steps.append(call("opts_destroy", **final))
    else:
        steps.extend([call("opts_destroy"), call("destroy", **final)])
    return q.finish("kms-constructor-" + ("omit-" + missing if missing else mode), steps)


def histories():
    return [program(mode) for mode in CASES] + [program("literal", item) for item in MISSING]
