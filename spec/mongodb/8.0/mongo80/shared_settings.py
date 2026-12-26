"""Validate extra options without loading an analyzer or issuing a database command."""

from dataclasses import replace

from . import classic_live, qe_pools, queryable as q, vault_names
from .terms import Contains, Kind, TextIncludes, require


PREFIX = "shared-settings-"
REQUIRED = "cryptSharedLibRequired"
PATH = "cryptSharedLibPath"
CASES = {"omitted": {}, "optional": {REQUIRED: False}, "required": {REQUIRED: True},
         "required-type": {REQUIRED: "true"}, "path-type": {PATH: 1}}
ISSUES = {"required": ("cryptSharedLibRequired", "failed to load the crypt_shared runtime library"),
          "required-type": ("Expected a bool", REQUIRED), "path-type": ("Expected a string", PATH)}
CONTROL = "client.qe_optional"
MISSING = "client.qe_required"
TYPE = "client.qe_extra_type"


def program(case, pooled):
    require(case in CASES and type(pooled) is bool, "known library setting and owner")
    rule = MISSING if case == "required" else TYPE if case in ISSUES else CONTROL
    steps = [qe_pools.pool("new_with_error")] if pooled else []
    for call in classic_live.configure(vault_names.MASTER):
        call = replace(call, rules=(rule,))
        if call.request["api"] == q.ENABLE:
            extra = {"mongocryptdBypassSpawn": True, **CASES[case]}
            steps.append(q.call(rule, q.OPTS + "set_extra", queryable=True, extra=extra))
            api = qe_pools.POOL + "enable_auto_encryption" if pooled else q.ENABLE
            call = q.call(rule, api, queryable=True, observeShared=True)
            if case in ISSUES:
                expected = {"events": [], "success": False, "error": Kind.POSITIVE,
                            "invalidArg": rule == TYPE, "sharedMissing": rule == MISSING,
                            "message": TextIncludes(ISSUES[case])}
                call = replace(call, expect=Contains(expected))
        steps.append(call)
    if pooled:
        steps.append(qe_pools.cleanup(qe_pools.APP, []))
    return q.finish(PREFIX + ("pool-" if pooled else "client-") + case, steps)


def histories():
    return [program(c, pool) for pool in (False, True) for c in CASES]
