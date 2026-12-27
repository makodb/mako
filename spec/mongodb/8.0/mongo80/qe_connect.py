"""Refuse a fixed loopback connection inside each KMS callback before any transport."""

from dataclasses import replace

from . import classic, classic_live, key_vault as v, queryable as q
from .terms import Bag, Contains, Kind, TextIncludes, require


CONFIG = "client.qe_connect"
CALLBACK = "client.qe_refusal"
STORE = "client.qe_refusal_state"
PREFIX = "mongoc_kms_connect_callback_"
PARAM = PREFIX + "params_"
ENDPOINT = "127.0.0.1:1"
MESSAGES = {"detail": "declined by fixture", "default": "KMS connect callback failed to connect",
            "silent": "KMS connect callback returned NULL for endpoint: " + ENDPOINT}


def configure(master, mode, automatic):
    require(mode in MESSAGES, "unknown callback behavior")
    config = classic_live.configure(master) if automatic else classic.configure(master, "local")
    for step in config:
        if step.request["api"].endswith("_set_kms_providers"):
            def option(api, **args):
                target = {"queryable": True} if automatic else {"vault": True, "plain": True}
                return q.call(CONFIG, api, connectOption=True, **target, **args)

            yield option(PREFIX + "new_with_user_data", behavior=mode)
            yield option((q.OPTS if automatic else v.PREFIX + "opts_") + "set_kms_connect_callback")
            yield option(PREFIX + "destroy")
            providers = {"kmip": {"endpoint": ENDPOINT}}
            step = replace(step, request={**step.request, "providers": providers, "declineConnection": True})
        yield replace(step, rules=(CONFIG,))


def failure(step, mode, *, automatic):
    calls = {PARAM + "get_host": "127.0.0.1", PARAM + "get_port": 1, PARAM + "get_user_data": True}
    if mode != "silent":
        calls[PARAM + "set_error"] = True
    why = {"message": TextIncludes((MESSAGES[mode],)), "streamConnect": True}
    result = {"events": step.expect.fields["events"], "success": False, "kmsCalls": [calls]}
    if automatic:
        result.update(error=Contains(why), rows=[])
    else:
        result.update(error=Kind.POSITIVE, **why)
    return replace(step, rules=(CALLBACK,), expect=Contains(result, ("id",)),
                   request={**step.request, "observeConnection": True, "observeEncryptionError": True})


def explicit(mode, master):
    steps = [q.plain(), *(replace(s, request={**s.request, "clientSlot": 1}) for s in v.seed([])),
             *configure(master, mode, False)]

    def operation(name, **kwargs):
        return v.call(name, CONFIG, clientSlot=1, **kwargs)

    steps.extend([operation("datakey_opts_new"), operation("datakey_opts_set_masterkey", masterKey={"keyId": "1"}),
                  failure(operation("create_datakey", provider="kmip"), mode, automatic=False),
                  operation("datakey_opts_destroy"), operation("destroy"),
                  replace(v.readback({"find": v.COLL, "filter": {}}, Bag([])), rules=(STORE,))])
    return q.finish("connect-explicit-" + mode, steps)


def automatic(mode, master, example):
    key = v.decoded(example["keys"]["kmip"])
    value = v.decoded(example["values"]["kmip"])
    require(key["masterKey"] == {"provider": "kmip", "keyId": "1"} and Kind.ENCRYPTED.accepts(value),
            "pinned KMIP fixture without endpoint override")
    raw = {"_id": 1, "encrypted_string_kmip": value}
    events = [q.event({"find": q.COLL, "filter": {}}), q.lookup([key["_id"]])]
    read = q.call(CALLBACK, "mongoc_collection_find_with_opts", database=q.DB, collection=q.COLL,
                  filter={}, events=events)
    verify = v.readback({"find": v.COLL, "filter": {}}, Bag([key]))
    steps = [q.plain(), *q.seed([key]), replace(classic_live.plain_docs([raw]), rules=(STORE,)),
             *configure(master, mode, True), failure(read, mode, automatic=True),
             replace(q.find({}, [raw], plain=True), rules=(STORE,)),
             replace(verify, rules=(STORE,), request={**verify.request, "clientSlot": 1})]
    return q.finish("connect-auto-" + mode, steps)


def histories(inputs):
    _, master, _ = q.fixtures(inputs)
    return [*(explicit(mode, master) for mode in MESSAGES),
            *(automatic(mode, master, inputs[0]["classicProviders"]) for mode in MESSAGES)]
