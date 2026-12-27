"""Public credential callbacks, automatic decryption and key cache behavior."""

from dataclasses import replace

from . import classic as c, classic_live as local, classic_special, key_vault as v, qe_generated, queryable as q
from .terms import Bag, Contains, Kind, TextIncludes, require


CONFIG = "client.qe_client_settings"
CACHE = "client.qe_auto_cache"
CREDS = "client.qe_credentials"
DECRYPT = "client.qe_delivery"
MODES = ("absent", "empty", "error", "silent", "provide")
CUSTOM = "local credential callback declined"
SILENT = "The user-provided callback for on-demand KMS credentials failed."
ERROR = {"empty": "no kms provider set", "absent": "no kms provider set", "error": CUSTOM, "silent": SILENT}


def on_demand(step, mode, master, *, automatic=False):
    """One empty provider limits lookup to the explicitly installed callback."""
    require(mode in MODES, "local credential callback")
    req = {**step.request, "providers": {"local": {}}, "onDemand": True}
    yield replace(step, request=req, rules=(CONFIG,))
    if mode != "absent":
        data = {"behavior": mode}
        if mode == "provide":
            data["material"] = master
        if automatic:
            yield q.call(CONFIG, q.OPTS + "set_kms_credential_provider_callback", queryable=True, **data)
        else:
            yield v.call("opts_set_kms_credential_provider_callback", CONFIG, clientSlot=1, **data)


def callback(mode):
    n = int(mode != "absent")
    return {"calls": n, "sameContext": True, "emptyParams": True, "emptyOutput": True}


def explicit(mode, master):
    steps = [q.plain(), *(replace(s, request={**s.request, "clientSlot": 1}) for s in v.seed([]))]
    for step in c.configure(master, "local"):
        if step.request["api"].endswith("_set_kms_providers"):
            steps.extend(on_demand(step, mode, master))
            steps.append(v.call("opts_set_tls_opts", CONFIG, clientSlot=1, tls={}))
        else:
            steps.append(step)
    calls, key = v.generated(0)
    result = calls[1]
    observed = {"credentials": callback(mode)}
    if mode == "provide":
        outcome = Contains({**result.expect.fields, **observed}, result.expect.absent)
    else:
        issue = 1729 if mode == "error" else Kind.POSITIVE if mode == "silent" else 1
        outcome = Contains({"success": False, "events": [], "error": issue, "clientEncryptionError": True,
                            "message": TextIncludes((ERROR[mode],)), **observed}, ("id",))
    calls[1] = replace(result, command="insert" if mode == "provide" else None, rules=(CREDS,), expect=outcome,
                       request={**result.request, "observeCredentials": True, "observeEncryptionError": True})
    steps.extend(replace(s, request={**s.request, "clientSlot": 1}) for s in calls)
    steps.append(c.option("destroy"))
    steps.append(v.readback({"find": v.COLL, "filter": {}}, Bag([key] if mode == "provide" else [])))
    return q.finish("credentials-explicit-" + mode, steps)


def automatic(master, *, expire=0, mode=None):
    require(expire in (0, 1), "short or disabled key expiry")
    for op in local.configure(master):
        if op.request["api"] == q.OPTS + "set_kms_providers" and mode is not None:
            yield from on_demand(op, mode, master, automatic=True)
            continue
        if op.request["api"] == q.ENABLE:
            for method, args in (("keyvault_client", {"slot": 1}), ("key_expiration", {"keyExpirationMS": expire}),
                                 ("tls_opts", {"tls": {}}), ("extra", {"extra": {"mongocryptdBypassSpawn": True}})):
                yield q.call(CONFIG, q.OPTS + "set_" + method, queryable=True, **args)
        yield op
    yield qe_generated.version(automatic=True)


def auto_case(inputs, *, expire=0, mode=None):
    key, master, encrypted = c.Provider(c.LOCAL).fixtures(inputs)
    raw = classic_special.row(encrypted)
    steps = [q.plain(), *q.seed([key]), local.plain_docs([raw]), *automatic(master, expire=expire, mode=mode)]
    for i in range(2 if mode is None else 1):
        if i:
            steps.append(q.call(CACHE, "mongoc_usleep_default_impl", queryable=True, usec=50000))
        events = [q.event({"find": q.COLL, "filter": {}})]
        # The cold path first requests credentials. It can request key documents only after that succeeds.
        if mode not in ERROR and (not i or expire):
            events.append(q.lookup([key["_id"]]))
        option = {} if mode is None else {"observeCredentials": True, "observeEncryptionError": True}
        result = {"rows": [classic_special.row("string0")]}
        if mode is not None:
            result["credentials"] = callback(mode)
        step = q.call(DECRYPT if mode else CACHE, "mongoc_collection_find_with_opts", database=q.DB, collection=q.COLL,
                      filter={}, events=events, result=result, **option)
        if mode in ERROR:
            issue = Contains({"clientEncryptionError": True, "message": TextIncludes((ERROR[mode],))})
            step = replace(step, expect=Contains({"success": False, "rows": [], "events": events, "error": issue,
                                                 "credentials": callback(mode)}))
        steps.append(step)
    steps.append(replace(q.find({}, [raw], plain=True), rules=(DECRYPT,)))
    return q.finish("credentials-" + ("auto-" + mode if mode else "expiry-" + str(expire)), steps)


def histories(inputs):
    _, master, _ = q.fixtures(inputs)
    return [*(explicit(mode, master) for mode in MODES),
            *(auto_case(inputs, mode=mode) for mode in MODES),
            *(auto_case(inputs, expire=expire) for expire in (0, 1))]
