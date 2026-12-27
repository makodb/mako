"""Force otherwise transient reply fields on privately owned deployments."""

from dataclasses import replace

from . import (analysis_command, analysis_orphans, dedicated, dedicated_auto, internal_info, interrupt, partitions, placement,
               replica, routing, topology)
from .model import Model
from .terms import (Bind, Contains, History, IfPresent, Kind, Long, Number, Ref, Step, TimeFloor,
                    ok, require)

SUITE = "reply-fields"


def clocks():
    p = topology.Primary("clocks")
    p.confirm()
    seed = p.model.steps.pop()
    after = Ref("writeClock", Kind.LOGICAL_TIME)
    stamp = Bind(after.name, after.kind)
    p.model.steps.append(replace(seed, rules=(*seed.rules, "reply.clocks"),
                                 expect=ok(n=Number(1, True), operationTime=stamp)))
    p.config(True)
    read = p.model.steps.pop()
    signature = Contains({"keyId": Kind.INT64, "hash": Kind.BINARY})
    cluster = Contains({"clusterTime": TimeFloor(after), "signature": signature})
    result = replace(read.expect, fields={**read.expect.fields, "operationTime": TimeFloor(after),
                                          "$clusterTime": cluster})
    p.model.steps.append(replace(read, rules=(*read.rules, "reply.clocks"), expect=result))
    return p.model.finish()


def queues():
    # Dispatch the same private insert under the backup lock. Its operation
    # id remains scoped to this connection and to this single cancellation.
    base = interrupt.interrupted()
    steps = []
    for step in base.steps:
        if "interrupt.observe" in step.rules:
            fields = step.expect.fields
            row, = fields["inprog"]
            waiting = replace(row, fields={**row.fields, "waitingForLock": True})
            steps.append(replace(step, rules=(*step.rules, "reply.waiter"),
                                 request={**step.request, "waitingForLock": True},
                                 expect=ok(fsyncLock=True, inprog=[waiting])))
            probe = internal_info.locks(held=True)
            resources = probe.expect.fields["lockInfo"]
            queues = {key: replace(resources.member.fields[key], minimum=1) for key in ("granted", "pending")}
            required = replace(resources, some=Contains(queues))
            steps.append(replace(probe, rules=(*probe.rules, "reply.waiter"),
                                 expect=ok(lockInfo=required), review=None))
        else:
            steps.append(replace(step, start_before=step.start_before + 1) if step.start_before else step)
    return replace(base, name="locks_waiter", steps=tuple(steps))


def partition(name):
    m = Model("partition_" + name, "items", "route_reply_" + name)
    intervals = partitions.prepare(m, equality=True)
    return m, intervals, m.database + "." + m.collection


def analysis():
    m, ranges, ns = partition("analysis")
    rows = list(m.state.data.values())
    step = analysis_command.command(ns, "_id", rows, readWriteDistribution=False)
    metrics = step.expect.fields["keyCharacteristics"]
    metrics = replace(metrics, fields={**metrics.fields, "numOrphanDocs": Long(0)})
    checked = replace(step.expect, fields={**step.expect.fields, "keyCharacteristics": metrics})
    rules = tuple(r for r in step.rules if r != "analysis.count")
    m.steps.append(replace(step, rules=(*rules, "reply.orphans"), expect=checked))
    partitions.resident(m, ranges)
    return History(m.name, m.finish().steps, replica.SHARDS)


def defragment():
    m, ranges, ns = partition("defragment")
    m.steps.append(routing.admin("balance.status", {"balancerStatus": 1}, ok(mode="off")))
    configure = {"configureCollectionBalancing": ns, "chunkSize": 2}
    m.steps.append(routing.admin("reply.defragment", {**configure, "defragmentCollection": True}, ok()))
    progress = Contains({"remainingChunksToProcess": IfPresent(Kind.NONNEGATIVE)})
    # The stopped balancer cannot promise that a running phase exists yet.
    details = Contains({"currentPhase": IfPresent(Kind.NONEMPTY), "progress": IfPresent(progress)})
    expected = ok(chunkSize=Number(2), balancerCompliant=False, firstComplianceViolation="defragmentingChunks",
                  details=details)
    m.steps.append(routing.admin("reply.defragment", {"balancerCollectionStatus": ns}, expected))
    m.steps.append(routing.admin("reply.defragment", {**configure, "defragmentCollection": False}, ok()))
    partitions.catalog(m, ranges)
    partitions.resident(m, ranges)
    return History(m.name, m.finish().steps, replica.SHARDS)


def occupied():
    # Use the same evacuation, delayed deletion and range cleanup as the
    # ordinary control. Stop before the first attempt to finish the drain.
    plan = dedicated_auto.program("cleanup")
    steps = list(plan.steps)
    index = steps.index(dedicated.completion())
    db = next(s.request["movePrimary"] for s in steps if s.command == "movePrimary")
    coll = next(s.request["insert"] for s in steps if s.command == "insert")
    proof = {"_id": -939, "drain": "sentinel"}
    require(not any(doc["_id"] == proof["_id"] for s in steps if s.command == "insert"
                    for doc in s.request["documents"]), "distinct sentinel")
    ns = db + "." + coll
    rules = (*routing.WIRE, "reply.occupied")
    add = Step(rules, {"insert": coll, "documents": [proof], "$db": db}, ok(n=Number(1, True)), on_member=True)
    read = {"find": coll, "filter": proof, "$db": db}
    present = Step(rules, read, placement.cursor([proof], ns), on_member=True)
    routed = Step(rules, read, placement.cursor([], ns))
    refused = routing.admin("reply.occupied", {dedicated.COMMAND: 1},
                            ok(state="pendingDataCleanup", pendingRangeDeletions=Number(0, True),
                               firstNonEmptyCollection=ns, msg="waiting for data to be cleaned up"))
    erase = {"delete": coll, "deletes": [{"q": proof, "limit": 1}], "$db": db}
    remove = Step(rules, erase, ok(n=Number(1, True)), on_member=True)
    steps[index:index] = [add, present, routed, refused, dedicated.listing("draining"), present,
                          remove, replace(routed, on_member=True)]
    return replace(plan, name="dedicated_occupied", steps=tuple(steps))


def paired():
    return analysis(), defragment(), occupied(), *analysis_orphans.histories()


def histories():
    return [clocks(), queues(), *paired()]
