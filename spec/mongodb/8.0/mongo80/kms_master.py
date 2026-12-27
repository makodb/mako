"""Cloud masterKey parsing and refusal before transport. No provider credentials are read."""

from dataclasses import replace

from . import key_vault as v, kms, qe_connect as connect, queryable as q
from .terms import Contains, Kind, require


FIELDS = "client.kms_aws_fields"
RETRY = "client.kms_aws_retry"
EMPTY = "client.kms_empty_vault"
LABELS = {"accessKeyId": "fixture-accessKeyId", "secretAccessKey": "fixture-secretAccessKey"}
PROVIDERS = ("aws", "aws:name1")
INVALID = {
    "empty": {}, "key": {"region": "r"}, "region": {"key": "k"},
    "key-type": {"key": 1, "region": "r"}, "region-type": {"key": "k", "region": 1},
    "unknown": {"key": "k", "region": "r", "invalid": True},
}
DECLINED = {"complete": "r", "region-text": "invalid"}
TOKEN_FIELDS = "client.kms_token_fields"
TOKEN_RETRY = "client.kms_token_retry"
TOKEN_LABELS = {"accessToken": "fixture-accessToken"}
TOKEN_PROVIDERS = ("azure", "azure:name1", "gcp", "gcp:name1")


def token_cases(provider):
    require(provider in TOKEN_PROVIDERS, "fixed token provider")
    base = provider.partition(":")[0]
    if base == "azure":
        master = {"keyVaultEndpoint": connect.ENDPOINT, "keyName": "k"}
    else:
        master = {"projectId": "p", "location": "l", "keyRing": "r", "keyName": "k",
                  "endpoint": connect.ENDPOINT}
    for key in kms.REQUIRED[base]:
        yield "missing-" + key, {k: v for k, v in master.items() if k != key}, False
    for key in (*kms.REQUIRED[base], *kms.OPTIONAL[base]):
        yield "type-" + key, {**master, key: 1}, False
    yield "unknown", {**master, "invalid": True}, False
    yield "complete", master, True
    yield "version", {**master, "keyVersion": "v"}, True


def setup(provider):
    require(provider in PROVIDERS + TOKEN_PROVIDERS, "fixed provider")
    token = provider in TOKEN_PROVIDERS
    rule = TOKEN_FIELDS if token else FIELDS
    flag = "declineToken" if token else "declineAWS"
    labels = TOKEN_LABELS if token else LABELS
    yield q.plain()
    for s in v.seed([]):
        yield replace(s, request={**s.request, "clientSlot": 1})

    def option(api, **kwargs):
        return q.call(rule, api, plain=True, vault=True, connectOption=True, **kwargs)

    yield v.call("opts_new", rule, clientSlot=1)
    yield v.call("opts_set_keyvault_client", rule, clientSlot=1)
    yield v.call("opts_set_keyvault_namespace", rule, database=v.DB, collection=v.COLL, clientSlot=1)
    yield option(connect.PREFIX + "new_with_user_data", behavior="detail")
    yield option(v.PREFIX + "opts_set_kms_connect_callback")
    yield option(connect.PREFIX + "destroy")
    yield v.call("opts_set_kms_providers", rule, clientSlot=1, **{flag: True}, providers={provider: labels})
    yield v.call("new", rule, clientSlot=1)
    yield v.call("opts_destroy", rule, clientSlot=1)


def _exercise(provider, case, master, transport):
    token = provider in TOKEN_PROVIDERS
    fields_rule, retry_rule = (TOKEN_FIELDS, TOKEN_RETRY) if token else (FIELDS, RETRY)
    rule = retry_rule if transport else fields_rule
    if transport:
        kms.master(provider, master)
    steps = list(setup(provider))

    def operation(name, **kwargs):
        return v.call(name, rule, clientSlot=1, **kwargs)

    steps.extend([operation("datakey_opts_new"), operation("datakey_opts_set_masterkey", masterKey=master)])
    attempt = operation("create_datakey", provider=provider)
    if not transport:
        expected = Contains({"events": [], "success": False, "kmsCalls": [], "error": Kind.POSITIVE,
                             "clientEncryptionError": True, "streamConnect": False}, ("id",))
        attempt = replace(attempt, request={**attempt.request, "observeConnection": True}, expect=expected)
    else:
        attempt = connect.failure(attempt, "detail", automatic=False)
        fields = attempt.expect.fields
        call, = fields["kmsCalls"]
        # One initial invocation and three network retries on the OpenSSL profile.
        result = replace(attempt.expect, fields={**fields, "kmsCalls": [dict(call) for _ in range(4)],
                                                 "clientEncryptionError": False})
        attempt = replace(attempt, rules=(retry_rule,), expect=result)
    read = v.readback({"find": v.COLL, "filter": {}, **v.RC}, [])
    steps.extend([attempt, operation("datakey_opts_destroy"), operation("destroy"),
                  replace(read, rules=(EMPTY,))])
    name = "named" if ":" in provider else "default"
    return q.finish("-".join([provider.partition(":")[0], name, case]), steps)


def program(provider, case):
    require(provider in PROVIDERS, "fixed AWS provider")
    require(case in INVALID or case in DECLINED, "fixed master key case")
    if case in INVALID:
        return _exercise(provider, case, INVALID[case], False)
    master = {"key": "k", "region": DECLINED[case], "endpoint": connect.ENDPOINT}
    return _exercise(provider, case, master, True)


def token_histories():
    return [_exercise(provider, case, master, transport) for provider in TOKEN_PROVIDERS
            for case, master, transport in token_cases(provider)]


def histories():
    return [program(provider, case) for provider in PROVIDERS for case in (*INVALID, *DECLINED)]
