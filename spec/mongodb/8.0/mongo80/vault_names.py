"""Validate the selected vault namespace at construction without contacting a provider."""

from dataclasses import replace

from . import classic_live, key_vault as v, qe_pools, queryable as q
from .terms import Binary, Contains, Kind, TextIncludes

PREFIX = "vault-namespace-"
BAD = "keyvault.bad"
EXPLICIT = "client.vault_name"
SINGLE = "client.vault_name_auto"
POOL = "client.vault_name_pool"
MASTER = Binary(bytes(96))


def rejected(step, rule, **extra):
    expected = Contains({"events": [], "success": False, "invalidNamespace": True, "error": Kind.POSITIVE,
                         "message": TextIncludes(('invalid: contains "."',)), **extra})
    return replace(step, request={**step.request, "observeVaultName": True}, rules=(rule,), expect=expected)


def explicit():
    def call(method, **options):
        return v.call(method, EXPLICIT, clientSlot=1, **options)

    return q.finish(PREFIX + "explicit", [
        q.plain(), call("opts_new"), call("opts_set_keyvault_namespace", database=BAD, collection=v.COLL),
        call("opts_set_keyvault_client"), call("opts_set_kms_providers", providers={"local": {"key": MASTER}}),
        rejected(call("new", observeConstructorError=True), EXPLICIT, invalidEncryptionArgument=False),
        call("opts_destroy")])


def automatic(pool, query_analysis):
    rule = POOL if pool else SINGLE
    steps = [qe_pools.pool("new_with_error")] if pool else []
    for step in (q.configure if query_analysis else classic_live.configure)(MASTER):
        api = step.request["api"]
        step = replace(step, rules=(rule,))
        if api == q.OPTS + "set_keyvault_namespace":
            step = replace(step, request={**step.request, "database": BAD})
        if api == q.ENABLE:
            if pool:
                step = q.call(rule, qe_pools.POOL + "enable_auto_encryption", queryable=True)
            step = rejected(step, rule, invalidArg=False, invalidState=False)
        steps.append(step)
    if pool:
        steps.append(qe_pools.cleanup(qe_pools.APP, []))
    return q.finish(PREFIX + ("pool-" if pool else "client-") + ("query" if query_analysis else "auto"), steps)


def histories():
    yield explicit()
    for pool in (False, True):
        for query_analysis in (False, True):
            yield automatic(pool, query_analysis)
