"""Compare aggregate completion with application-visible decryption on a private replica."""

from dataclasses import replace

from . import classic_live, key_vault as v, queryable as q, replica, server_faults as faults
from . import server_retries, stable_client, vault_prose as source
from .terms import Binary, Bind, Contains, Kind, Metric, Ref, TextIncludes, ok, require


CONTROL = "client.vault_event_control"
SETUP = "client.vault_event_setup"
COMMAND = "client.vault_event_command"
NETWORK = "client.vault_event_network"
REJECT = "client.vault_event_reject"
SUCCESS = "client.vault_event_success"
CASES = (COMMAND, NETWORK, REJECT, SUCCESS)
DB, COLL = "db", "decryption_events"
INVALID = Ref("invalidLocalExample", Kind.ENCRYPTED)


def invalid_fixture(request):
    """The public driver's negative test changes one byte of a copy of its local example."""
    value = request["document"]["encrypted"]
    require(request["api"] == "mongoc_collection_insert_one" and request["database"] == DB
            and request["collection"] == COLL and request["invalidLocalFixture"] is True
            and Kind.ENCRYPTED.accepts(value) and value.data, "expected local decryption event example")
    invalid = Binary(value.data[:-1] + bytes([value.data[-1] ^ 1]), value.subtype)
    return {**request, "document": {"encrypted": invalid}}


def control(case, *, off=False):
    data = {"errorCode": 123}
    if case == NETWORK:
        data["closeConnection"] = True
    install = server_retries.fail("aggregate", **data)
    command = faults.disable(install) if off else install
    base = faults.BASE
    count = Metric(Ref(base, Kind.NONNEGATIVE), 1) if off else Bind(base, Kind.NONNEGATIVE)
    return replace(faults.control(command, count, shared=False), rules=(CONTROL,))


def application_insert(case):
    value = Bind(INVALID.name, INVALID.kind, fresh=True) if case == REJECT else source.PAYLOAD
    row = Contains({"encrypted": value})
    event = q.event({"insert": COLL, "documents": [row]}, DB)
    args = {"invalidLocalFixture": True} if case == REJECT else {}
    return q.call(SETUP, "mongoc_collection_insert_one", database=DB, collection=COLL,
                  document={"encrypted": source.PAYLOAD}, events=[event],
                  result={"reply": Contains({"insertedCount": 1})}, **args)


def aggregate(case, key):
    events = [q.event({"aggregate": COLL, "pipeline": [], "cursor": {}}, DB)]
    rows = []
    if case == COMMAND:
        error = Contains({"domain": "server", "code": 123})
        completion = Contains({"phase": "failed", "server": True, "code": 123})
    elif case == NETWORK:
        error = Contains({"streamSocket": True})
        completion = Contains({"phase": "failed", "streamSocket": True})
    else:
        events.append(q.lookup([key["_id"]]))
        value = INVALID if case == REJECT else source.PAYLOAD
        cursor = Contains({"firstBatch": [Contains({"encrypted": value})]})
        completion = {"phase": "succeeded", "reply": ok(cursor=cursor)}
        if case == REJECT:
            error = Contains({"clientEncryptionError": True, "code": 1,
                              "message": TextIncludes(("HMAC validation failure",))})
        else:
            rows = [Contains({"encrypted": "hello"})]
    call = q.call(case, "mongoc_collection_aggregate", database=DB, collection=COLL, pipeline=[], opts={},
                  events=events, observeDecryptionEvents=True, observeEncryptionError=True,
                  result={"rows": rows, "aggregateCompletions": [completion]})
    if case == SUCCESS:
        return call
    return replace(call, expect=Contains({**call.expect.fields, "success": False, "error": error}))


def program(master, case):
    create, key = v.generated(0)
    event = q.event({"create": COLL}, DB)
    steps = [replace(q.plain(), rules=(SETUP,)),
             q.call(SETUP, "mongoc_database_command_simple", database=DB, command={"create": COLL},
                    result={"reply": ok()}, events=[event], plain=True)]
    for c in (*v.setup([], master), *create, *source.encrypt(key, "hello", SETUP), v.call("destroy")):
        steps.append(replace(c, request={**c.request, "clientSlot": 1}))
    steps.extend(classic_live.configure(master))
    if case in (COMMAND, NETWORK):
        steps.extend([control(case), aggregate(case, key), control(case, off=True)])
    else:
        steps.extend([application_insert(case), aggregate(case, key)])
    compiled = tuple(stable_client.annotate(c, None) for c in steps)
    return v.Program("vault-events-" + str(CASES.index(case) + 1), compiled, replica.VAULT_FAULTS)


def histories(rows):
    master = source.fixture(rows)
    return [program(master, case) for case in CASES]
