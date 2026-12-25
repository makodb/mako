"""A successful key read followed by a declined destination connection."""

from dataclasses import replace

from . import key_vault as v, kms_master as destinations, qe_connect as connect, queryable as q, vault_writes as w
from .terms import require


CONFIG = "client.rotation_callback"
FAILURE = "client.rotation_declined"
VISIBLE = "client.rotation_unmodified"
PROVIDERS = ("aws", "azure", "gcp")


def configure(provider, master):
    def option(api, **kwargs):
        return q.call(CONFIG, api, vault=True, connectOption=True, **kwargs)

    yield v.call("opts_new", CONFIG)
    yield v.call("opts_set_keyvault_client", CONFIG)
    yield v.call("opts_set_keyvault_namespace", CONFIG, database=v.DB, collection=v.COLL)
    yield option(connect.PREFIX + "new_with_user_data", behavior="detail")
    yield option(v.PREFIX + "opts_set_kms_connect_callback")
    yield option(connect.PREFIX + "destroy")
    aws = provider == "aws"
    label = destinations.LABELS if aws else destinations.TOKEN_LABELS
    flag = "declineAWS" if aws else "declineToken"
    providers = {"local": {"key": master}, provider: label}
    yield v.call("opts_set_kms_providers", CONFIG, providers=providers, localRotation=True, **{flag: True})
    yield v.call("new", CONFIG)
    yield v.call("opts_destroy", CONFIG)


def destination(provider):
    if provider == "aws":
        return {"key": "k", "region": "r", "endpoint": connect.ENDPOINT}
    return next(master for case, master, _ in destinations.token_cases(provider) if case == "complete")


def program(inputs, provider):
    require(provider in PROVIDERS, "fixed rotation destination")
    original, master = v.fixtures(inputs)
    key = v.decoded(inputs[0][w.REWRAP][4])
    require(key == original[1] and key[v.NAMES] == [v.PRIMARY], "published local rotation key")
    steps = [*v.seed([key]), *configure(provider, master), v.call(w.META + "new", w.RESULT)]
    find = {"find": v.COLL, "filter": {}, **v.RC}
    operation = v.call("rewrap_many_datakey", FAILURE, filter={}, command=find,
                       provider=provider, masterKey=destination(provider))
    failure = connect.failure(operation, "detail", automatic=False)
    fields = failure.expect.fields
    call, = fields["kmsCalls"]
    expected = replace(failure.expect, fields={**fields, "clientEncryptionError": False,
                                               "kmsCalls": [dict(call) for _ in range(4)]})
    steps.extend([replace(failure, rules=(FAILURE,), expect=expected), w.inspect(False),
                  v.call(w.META + "destroy", w.RESULT), replace(w.read([key]), rules=(VISIBLE,))])
    return v.finish("rotation-declined-" + provider, 0, steps)


def histories(inputs):
    return [program(inputs, provider) for provider in PROVIDERS]
