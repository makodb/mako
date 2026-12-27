"""Manual evacuation of the final chunk while the balancer is stopped."""

from dataclasses import replace

from . import jumbo, owners, placement, ranges, replica, routing
from .terms import Bag, Contains, History, IfPresent, Kind, Number, SourceReview, Step, ok, require


JUMBO = "owners_last_jumbo"
ORDINARY = "owners_last_ordinary"
LOCAL, EAST = routing.SHARD, owners.SHARD


def stopped():
    return routing.admin("drain.stopped", {"balancerStatus": 1}, ok(mode="off", inBalancerRound=False))


def move(ns, to, *, force=False):
    require(to in (LOCAL, EAST) and type(force) is bool and not (force and to == EAST), "one manual movement")
    request = {"moveChunk": ns, "find": ranges.point(jumbo.KEY), "to": to, "_waitForDelete": True}
    if force:
        request["forceJumbo"] = True
    return routing.admin("drain.force" if force else "drain.move", request, ok())


def placement_map(owner):
    require(owner in (LOCAL, EAST), "one known owner")
    query = {"find": "chunks", "filter": {"uuid": jumbo.UUID},
             "projection": {"_id": 0, "shard": 1}, "sort": {"min.code": 1}, "$db": "config"}
    rows = [{"shard": shard} for shard in (LOCAL, owner, LOCAL)]
    return Step((*routing.WIRE, "drain.map"), query, placement.cursor(rows, "config.chunks"))


def work(marked):
    require(type(marked) is bool, "count only the observed jumbo flags")
    pending = owners.ongoing()
    left = pending.fields["remaining"]
    counts = replace(left, fields={**left.fields, "chunks": Number(1, True),
                                   "jumboChunks": Number(int(marked), True)})
    status = replace(pending, fields={**pending.fields, "remaining": counts})
    return routing.admin("drain.work", {"removeShard": EAST}, status)


def copies(model, owner):
    require(owner in (LOCAL, EAST), "check donor and recipient")
    model.issue({"find": model.collection, "sort": {"_id": 1}})
    read = model.steps[-1]
    model.steps[-1] = replace(read, rules=(*read.rules, "drain.copies"))
    empty = placement.cursor([], model.database + "." + model.collection)
    rules = (*routing.WIRE, "drain.copies")
    model.steps.append(replace(read, rules=rules, expect=read.expect if owner == LOCAL else empty, on_member=True))
    model.steps.append(owners.DataStep(rules, read.request, read.expect if owner == EAST else empty))


def retained():
    # This independent membership prediction has no bindings from setup.
    return ok(shards=Bag([Contains({"_id": name, "host": Kind.NONEMPTY, "state": Number(1, True),
                                    "draining": True if name == EAST else IfPresent(False)})
                          for name in (LOCAL, EAST)]))


def last_chunk(marked):
    require(type(marked) is bool, "ordinary interval or one marked jumbo interval")
    m, ns = jumbo.setup(JUMBO if marked else ORDINARY)
    m.steps.extend((owners.primary_row(m.database, LOCAL), stopped(), move(ns, EAST), placement_map(EAST)))
    rows = jumbo.data() if marked else [{"_id": 1, "code": jumbo.KEY}]
    m.issue({"insert": m.collection, "documents": rows}, sequence="documents")
    m.steps.append(jumbo.observe(False, owner=EAST))
    copies(m, EAST)
    if marked:
        m.steps.append(routing.admin("balance.toggle", {"balancerStart": 1}, ok()))
    # No database or unsharded collection belongs to the donor.
    start, listing = owners.drain(paused=True).steps[2:4]
    m.steps.extend((start, listing))
    if marked:
        m.steps.extend((jumbo.observe(True, wait=True, owner=EAST),
                        routing.admin("chunk.quiesce", {"balancerStop": 1}, ok())))
    m.steps.extend((stopped(), jumbo.observe(marked, owner=EAST), work(marked), owners.draining(),
                    move(ns, LOCAL, force=marked), placement_map(LOCAL)))
    copies(m, LOCAL)
    m.steps.append(stopped())
    if marked:
        # The release test explicitly waits for completion after forceJumbo.
        # Check the manual's incompatible membership prediction separately.
        m.steps.append(completion())
        m.steps.append(stopped())
        member = routing.listing()
        m.steps.append(replace(member, rules=(*member.rules, "drain.gone"),
                               review=SourceReview("drain.retained", retained())))
        m.steps.append(routing.admin("balance.toggle", {"balancerStart": 1}, ok()))
    else:
        # The manual still requires draining even after the work count reaches zero.
        m.steps.extend(owners.drain(paused=True).steps[5:])
    m.steps.extend((owners.primary_row(m.database, LOCAL), placement_map(LOCAL)))
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    return History(m.name, m.finish().steps, replica.SHARDS)


def completion():
    finish = routing.admin("drain.finish", {"removeShard": EAST}, ok(state="completed", shard=EAST))
    return replace(finish, pending=owners.ongoing())


def histories():
    return [last_chunk(False), last_chunk(True)]
