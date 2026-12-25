"""AWS masterKey parsing and refusal before transport. No provider credentials are read."""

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


def setup(provider):
    require(provider in PROVIDERS, "fixed AWS provider")
    yield q.plain()
    for s in v.seed([]):
        yield replace(s, request={**s.request, "clientSlot": 1})

    def option(api, **kwargs):
        return q.call(FIELDS, api, plain=True, vault=True, connectOption=True, **kwargs)

    yield v.call("opts_new", FIELDS, clientSlot=1)
    yield v.call("opts_set_keyvault_client", FIELDS, clientSlot=1)
    yield v.call("opts_set_keyvault_namespace", FIELDS, database=v.DB, collection=v.COLL, clientSlot=1)
    yield option(connect.PREFIX + "new_with_user_data", behavior="detail")
    yield option(v.PREFIX + "opts_set_kms_connect_callback")
    yield option(connect.PREFIX + "destroy")
    yield v.call("opts_set_kms_providers", FIELDS, clientSlot=1, declineAWS=True, providers={provider: LABELS})
    yield v.call("new", FIELDS, clientSlot=1)
    yield v.call("opts_destroy", FIELDS, clientSlot=1)


def program(provider, case):
    require(case in INVALID or case in DECLINED, "fixed master key case")
    steps = list(setup(provider))
    rule = FIELDS if case in INVALID else RETRY

    def operation(name, **kwargs):
        return v.call(name, rule, clientSlot=1, **kwargs)

    if case in INVALID:
        master = INVALID[case]
    else:
        master = {"key": "k", "region": DECLINED[case], "endpoint": connect.ENDPOINT}
        kms.master(provider, master)
    steps.extend([operation("datakey_opts_new"), operation("datakey_opts_set_masterkey", masterKey=master)])
    attempt = operation("create_datakey", provider=provider)
    if case in INVALID:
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
        attempt = replace(attempt, rules=(RETRY,), expect=result)
    read = v.readback({"find": v.COLL, "filter": {}, **v.RC}, [])
    steps.extend([attempt, operation("datakey_opts_destroy"), operation("destroy"),
                  replace(read, rules=(EMPTY,))])
    name = "named" if ":" in provider else "default"
    return q.finish("aws-" + name + "-" + case, steps)


def histories():
    return [program(provider, case) for provider in PROVIDERS for case in (*INVALID, *DECLINED)]
