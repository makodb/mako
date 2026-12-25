"""Select published aliases, rotate generated local keys and reopen the vault."""

from dataclasses import replace

from . import key_vault as v, vault_explicit as local, vault_writes as w
from .terms import Bag, Bind, KeyUpdates, Kind, Ref, require


SELECT = "client.rotation_select"
ROTATE = "client.rotation_update"
VERIFY = "client.rotation_reopen"
NAMED_SOURCE = "aws:name1_key"


def aliases(documents):
    labels = []
    for doc in documents:
        label, = doc[v.NAMES]
        labels.append(label)
    require(labels and len(set(labels)) == len(labels), "one distinct alias per key")
    return labels


def name(query):
    (op, label), = query[v.NAMES].items()
    require(op in ("$ne", "$eq"), "published rotation predicate")
    return "filter-" + label.replace(":", "-") + "-" + op[1:]


def matches(query, labels):
    (op, target), = query[v.NAMES].items()
    require(target in labels and op in ("$eq", "$ne"), "rotation alias")
    return [i for i, label in enumerate(labels) if (label == target) == (op == "$eq")]


def seal(key, label, i):
    yield v.call("encrypt_opts_new", VERIFY)
    yield v.call("encrypt_opts_set_algorithm", VERIFY, algorithm=local.DETERMINISTIC)
    yield v.call("encrypt_opts_set_keyaltname", VERIFY, keyAltName=label)
    yield v.call("encrypt", VERIFY, command=local.key_find(key, alternate=True),
                 value=label, expect={"value": Bind(f"sealed{i}", Kind.ENCRYPTED, fresh=True)})
    yield v.call("encrypt_opts_destroy", VERIFY)


def changes(keys, selected):
    statements, after = [], list(keys)
    for i in selected:
        cmd, after[i] = w.rewrite(keys[i], local.SECOND, slot=f"wrapped{i}")
        statement, = cmd["updates"]
        statements.append(statement)
    return {"update": v.COLL, "ordered": True, "updates": KeyUpdates(statements), **v.WC}, after


def program(inputs, labels, query):
    _, master = v.fixtures(inputs)
    _, other, _ = local.fixture(inputs[0][local.EXPLICIT], local.SECOND)
    extra = {local.SECOND: {"key": other}}
    keys = []
    steps = v.setup([], master)
    for i, label in enumerate(labels):
        calls, key = v.generated(i, names=[label])
        steps.extend(calls)
        keys.append(key)
    steps.append(v.call("destroy"))
    steps.extend(v.initialize(master))
    for i, (key, label) in enumerate(zip(keys, labels, strict=True)):
        steps.extend(seal(key, label, i))
    # Neither rotation nor the final decryption can use an earlier handle's cache.
    steps.append(v.call("destroy"))
    steps.extend(v.initialize(master, additional=extra))
    selected = matches(query, labels)
    find = {"find": v.COLL, "filter": query, **v.RC}
    probe = v.readback(find, Bag([keys[i] for i in selected]))
    steps.append(replace(probe, rules=(SELECT,)))
    command, after = changes(keys, selected)
    steps.extend([v.call(w.META + "new", w.RESULT),
                  v.call("rewrap_many_datakey", ROTATE, filter=query, provider=local.SECOND, command=find,
                         expect={"events": [v.event(find), v.event(command)]}),
                  w.inspect(True, count=len(selected)), v.call(w.META + "destroy", w.RESULT),
                  replace(w.read(after), rules=(ROTATE,)), v.call("destroy")])
    steps.extend(v.initialize(master, additional=extra))
    for i, (key, label) in enumerate(zip(keys, labels, strict=True)):
        steps.append(v.call("decrypt", VERIFY, command=local.key_find(key),
                            value=Ref(f"sealed{i}", Kind.ENCRYPTED), expect={"value": label}))
    return v.finish(name(query), 0, steps)


def histories(inputs):
    row, = inputs
    for file in (w.REWRAP, w.NAMED):
        labels = aliases(row[file])
        for label in labels:
            yield program(inputs, labels, {v.NAMES: {"$ne": label}})
        if file == w.NAMED:
            yield program(inputs, labels, {v.NAMES: {"$eq": NAMED_SOURCE}})
