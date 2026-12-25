"""Individual write errors before and after a size split."""

from dataclasses import replace

from . import bulk_client, bulk_sizes, stable_client
from .client import Client, ClientHistory, ComparedCall
from .terms import require, same_pattern

PREFIX = "driver-split-errors-"
PUBLIC = "client.bulk_split_errors"
RELEASE = "client.bulk_first_error_261"


def prepare(tag, duplicates):
    state, setup = {}, []
    names = [f"contract.bulk_size_{tag}_{s}" for s in "abb"]
    for i in duplicates:
        client = Client("size_prepare")
        ns = names[i]
        client.collection = ns.split(".", 1)[1]
        client.data = state.setdefault(ns, {})
        client.insert([{"_id": i, "seed": True}])
        setup.extend(client.calls)
    return state, setup


def history(ordered, duplicates, verbose):
    tag = f"{int(ordered)}_{''.join(map(str, duplicates))}_{int(verbose)}"
    args = bulk_sizes.vector("error_" + tag, 512, ordered, verbose)
    before, setup = prepare("error_" + tag, duplicates)
    ns = args["models"][0]["insertOne"]["namespace"]
    args["models"].append({"insertOne": {"namespace": ns, "document": {"_id": 3}}})
    call, after = bulk_client.execute(before, args)
    expect = bulk_sizes.events(call.expect, args, False)
    events = expect.fields["events"]
    require([len(e["command"].fields["ops"]) for e in events] == [2, 2], "fixed split after item one")
    first = min(duplicates)
    if ordered and first < 2:
        # Stop sending *batches* after the one containing the first failure.
        expect = replace(expect, fields={**expect.fields, "events": events[:1]})
    call = replace(call, rules=(*call.rules, PUBLIC), expect=expect)
    if ordered and first == 2:
        # The first error has original index two but batch-local index zero.
        fields = dict(expect.fields)
        del fields["result"]
        local = replace(expect, fields=fields, absent=(*expect.absent, "result"))
        call = ComparedCall.alongside(call, RELEASE, local)
    return ClientHistory(PREFIX + tag, (*setup, call, *bulk_sizes.projected(dict(sorted(after.items())))))


def clients():
    for ordered in (True, False):
        for duplicate in (1, 2):
            yield history(ordered, (duplicate,), True)
        yield history(ordered, (2,), False)
    yield history(False, (1, 2), True)
    yield history(True, (0,), True)


def independent(plan, index):
    return (len(plan.steps) - index in (1, 2)
            and any(same_pattern(plan, p) for p in stable_client.ordinary(clients())))
