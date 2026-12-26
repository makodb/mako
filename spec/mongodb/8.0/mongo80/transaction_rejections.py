"""Reject transaction options locally and observe the state that survives."""

from dataclasses import replace

from . import client_txn_opts, stable_client
from .client import Call, ComparedCall
from .terms import Contains, Long, TextIncludes, ok, require, same_pattern
from .transaction_client import TransactionClient


SUITE = "transaction-rejections"
PREFIX = "driver-txn_local_"
READS = ("find_with_opts", "command_with_opts", "read_command_with_opts")
WRITES = ("insert_one", "write_command_with_opts")
READ = "client.txn_local_read"
WRITE = "client.txn_local_write"
PREF = "client.txn_local_preference"
ZERO = "client.txn_local_unack"
START = "client.txn_mode"
PRESERVE = "client.txn_local_state"
PRIMARY = "client.txn_primary_read"
MESSAGES = {
    READ: ("Cannot set read concern after starting a transaction.", "Cannot set read concern after starting transaction"),
    WRITE: ("Cannot set write concern after starting a transaction.", "Cannot set write concern after starting transaction"),
    PREF: ("read preference in a transaction must be primary", "Read preference in a transaction must be primary"),
    ZERO: ("transactions do not support unacknowledged write concerns",
           "Transactions do not support unacknowledged write concern"),
}


def rejection(rule, request, command):
    public, release = MESSAGES[rule]

    def expected(message):
        issue = {"message": message}
        if rule == ZERO:
            issue["invalidState"] = True
        return Contains({"success": False, "events": [], "error": Contains(issue)})

    wording = TextIncludes((public,)) if rule in (PREF, ZERO) else public
    step = Call((rule,), command, request, expected(wording))
    return ComparedCall.alongside(step, rule + "_261", expected(release))


def statement(c, api, mode):
    read = api in READS
    command = "find" if read else "insert"
    args = {"api": "mongoc_collection_" + api, "collection": c.collection, "useSession": True}
    if api == "insert_one":
        args["document"] = {"_id": 4}
    elif api == "find_with_opts":
        args["filter"] = {"_id": 1}
    elif read:
        args["command"] = {"find": c.collection, "filter": {"_id": 1}}
    else:
        args["command"] = {"insert": c.collection, "documents": [{"_id": 4}]}
    if mode is None:
        args["opts"] = {"readConcern": {"level": "local"}} if read else {"writeConcern": {"w": 1}}
    return rejection(PREF if mode else READ if read else WRITE, args, command)


def program(api, mode, started):
    require(api in (*READS, *WRITES) and type(started) is bool
            and (mode is None or api in READS and mode in ("primary", "secondary", "nearest")), "local statement case")
    suffix = (mode or "concern") + "_" + api + ("_running" if started else "_first")
    c = TransactionClient("local_" + suffix)
    c.insert([{"_id": 1}])
    if mode:
        opts = client_txn_opts.Transaction(c.calls)
        opts.set(client_txn_opts.PREFS, mode)
        opts.set(client_txn_opts.WRITE, 1)
        c.begin()
        begin = c.calls[-1]
        c.calls[-1] = replace(begin, rules=(*begin.rules, START),
                              request={"api": begin.request["api"], "transactionSlot": opts.slot})
        opts.destroy()
    else:
        c.begin(level="majority", w="majority")
    if started:
        c.insert([{"_id": 2}])
    c.inspect()
    if mode == "primary":
        selector = {"_id": 1}
        command = {"find": c.collection, "filter": selector}
        if api == "find_with_opts":
            c.call(api, {"filter": selector}, (PRIMARY,), [command], rows=[selector])
        else:
            cursor = Contains({"id": Long(0), "ns": "contract." + c.collection, "firstBatch": [selector]})
            c.call(api, {"command": command}, (PRIMARY,), [command], reply=ok(cursor=cursor))
        c.inspect()
    else:
        c.calls.append(statement(c, api, mode))
        inspect_rejection(c)
    # A local rejection must not consume startTransaction or abort
    # the active transaction. Writes may still use a non-primary mode.
    c.insert([{"_id": 3}])
    c.complete(started)
    c.inspect()
    c.find({}, sort={"_id": 1})
    c.end()
    return c.finish()


def inspect_rejection(c):
    c.inspect()
    for slot in (-2, -1):
        step = c.calls[slot]
        c.calls[slot] = replace(step, rules=(*step.rules, PRESERVE))


def unacknowledged():
    c = TransactionClient("local_unack")
    c.inspect()
    c.calls.append(rejection(ZERO, {"api": "mongoc_client_session_start_transaction", "w": 0}, None))
    inspect_rejection(c)
    c.end()
    return c.finish()


def histories():
    cases = [program(api, None, started) for api in (*READS, *WRITES) for started in (False, True)]
    cases.extend(program(api, mode, started) for api in READS for mode in ("primary", "secondary", "nearest")
                 for started in (False, True))
    return list(stable_client.ordinary([*cases, unacknowledged()]))


def registered(plan):
    return plan.name.startswith(PREFIX) and any(p.name == plan.name and same_pattern(p, plan) for p in histories())


def independent(plan, index):
    return (type(index) is int and 1 <= index < len(plan.steps)
            and type(plan.steps[index - 1]) is ComparedCall and registered(plan))
