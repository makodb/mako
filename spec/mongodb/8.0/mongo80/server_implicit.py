"""Perform the published implicit-session retries against a private replica member."""

from dataclasses import replace

from . import crud_programs, implicit_reads, monitored_concern, retry_writes, server_faults, server_writes, stable_client
from .client import Client
from .terms import Contains, Long, Number, ok, require


READ = "client.fault_implicit"
WRITE = "client.fault_monitored"
ORIGINAL = "command_monitoring/unified/writeConcernError"
MIRROR = "command-logging-and-monitoring/monitoring/writeConcernError"
LOOKUPS = {(c.suite, c.index): c for c in implicit_reads.CASES}


def fixture(database, collection, docs):
    client = Client("initial_data")
    client.collection = collection
    client.insert(docs, many=True)
    return client, crud_programs.located(client.calls.pop(), database)


def native(plan, seed, application, after, point, suite, index, owner):
    steps, start = server_writes.seed_before_install([seed, application, *after], 1)
    plan, = stable_client.ordinary([replace(plan, steps=tuple(steps))])
    return server_faults.with_control(plan, suite, index, 0, point, start, start + 1, 1, shared=True, owner=owner)


def read(case):
    require(case in implicit_reads.CASES, "published session retry")
    plan, _ = case.compile()
    call, = plan.steps
    _, seed = fixture(case.database, case.collection, case.source()[0])
    fields = dict(call.expect.fields)
    failure = {"error": {"code": case.code}}
    point = {"configureFailPoint": "failCommand", "mode": {"times": 1},
             "data": {"failCommands": ["find"], "errorCode": case.code}}
    callbacks = server_writes.callbacks(fields["events"], [failure, "send"], [])
    cursor = {"id": Long(0), "ns": case.database + "." + case.collection, "firstBatch": fields["rows"]}
    callbacks[-1]["reply"] = ok(cursor=Contains(cursor))
    application = replace(call, rules=(READ,),
                          request={**call.request, "observeAttempts": True, "observeServerReplies": True},
                          expect=replace(call.expect, fields={**fields, "attemptEvents": callbacks}))
    return native(plan, seed, application, [], point, case.suite, case.index, "client0")


def concern():
    plan, _ = monitored_concern.Case().compile()
    db = monitored_concern.DB
    client, seed = fixture(db, monitored_concern.COLL, [{"_id": 1, "x": 11}])
    client.insert([{"_id": 2, "x": 22}])
    call = crud_programs.located(client.calls.pop(), db)
    fields = dict(call.expect.fields)
    event, = fields["events"]
    # insertOne takes only the document. The driver adds ordered to the command.
    command = event["command"]
    event = {**event, "command": replace(command, fields={**command.fields, "ordered": True})}
    starts = [retry_writes.attempt(event), retry_writes.attempt(event, reference=True)]
    extra = {"writeConcernError": {"code": 91}, "errorLabels": ["RetryableWriteError"]}
    point = {"configureFailPoint": "failCommand", "mode": {"times": 1}, "data": {"failCommands": ["insert"], **extra}}
    normal = ok(n=Number(1, True))
    callbacks = server_writes.callbacks(starts, [{"append": extra}, "send"], [normal])
    callbacks[-1]["reply"] = normal
    fields.update(events=starts, attemptEvents=callbacks,
                  reply=replace(fields["reply"], absent=("writeErrors", "writeConcernErrors", "writeConcernError")))
    application = replace(call, rules=(WRITE,),
                          request={**call.request, "observeAttempts": True, "observeServerReplies": True},
                          expect=replace(call.expect, fields=fields))
    client.find({}, sort={"_id": 1})
    readback = crud_programs.located(client.calls.pop(), db)
    return native(plan, seed, application, [readback], point, ORIGINAL, 0, "client")


def histories():
    for case in implicit_reads.CASES:
        yield read(case)
    yield concern()
