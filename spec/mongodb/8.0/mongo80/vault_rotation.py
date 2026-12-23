"""Rotate two keys using the existing local providers or reject an incomplete configuration."""

from dataclasses import replace

from . import key_vault as v, vault_explicit as local, vault_writes as w
from .terms import Contains, KeyUpdates


CURRENT = "client.vault_current"
NO_PROVIDER = "client.vault_unconfigured"
FINAL = "client.vault_after_rotation"


def update(keys):
    statements, after = [], []
    for i, key in enumerate(keys):
        cmd, stored = w.rewrite(key, key["masterKey"]["provider"], slot="wrapped" + str(i))
        stmt, = cmd["updates"]
        statements.append(stmt)
        after.append(stored)
    command = {"update": v.COLL, "ordered": True, "updates": KeyUpdates(statements), **v.WC}
    return command, after


def program(inputs, *, missing):
    original, master = v.fixtures(inputs)
    second, other, example = local.fixture(inputs[0][local.EXPLICIT], local.SECOND)
    keys = [original[1], second]
    extra = {local.SECOND: {"key": other}}
    steps = v.setup(keys, master, additional=None if missing else extra)
    find = {"find": v.COLL, "filter": {}, **v.RC}
    steps.append(v.call(w.META + "new", w.RESULT))
    if missing:
        invoke = v.call("rewrap_many_datakey", NO_PROVIDER, filter={}, provider="local", command=find)
        error = Contains({"events": [v.event(find)], "success": False, "clientEncryptionError": True}, ("reply",))
        steps.extend([replace(invoke, expect=error), w.inspect(False)])
        after = keys
    else:
        command, after = update(keys)
        invoke = v.call("rewrap_many_datakey", CURRENT, filter={}, command=find,
                        expect={"events": [v.event(find), v.event(command)]})
        steps.extend([invoke, w.inspect(True, count=len(keys))])
    steps.extend([v.call(w.META + "destroy", w.RESULT), replace(w.read(after), rules=(FINAL,)), v.call("destroy")])
    steps.extend(v.initialize(master, additional=extra))
    steps.append(v.call("decrypt", FINAL, value=example, command=local.key_find(second), expect={"value": "foobar"}))
    return v.finish("rotation", int(missing), steps)


def histories(inputs):
    return [program(inputs, missing=missing) for missing in (False, True)]
