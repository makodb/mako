"""Hold split ranges through an observed balancing round, then release them."""

from dataclasses import replace

from . import dedicated, dedicated_auto as auto, dedicated_ranges, owners, partition_distribution as stats
from . import partition_drain as drain, partitions, replica, routing
from .terms import Advanced, Bind, History, Kind, Metric, Ref, WithinDelay, ok, require


SUITE = "partition-pause"
ROUND = "partition.round"
HOLD = "partition.paused"
BALANCE, MIGRATE = "balance", "migrate"
ORDERS = ((BALANCE,), (MIGRATE,), (BALANCE, MIGRATE), (MIGRATE, BALANCE))


def switch(ns, control, allowed):
    require(control in (BALANCE, MIGRATE) and type(allowed) is bool, "one explicit collection switch")
    if control == BALANCE:
        cmd = {"configureCollectionBalancing": ns, "enableBalancing": allowed}
    else:
        cmd = {"setAllowMigrations": ns, "allowMigrations": allowed}
    return routing.admin(HOLD, cmd, ok())


def observed(index):
    require(type(index) is int and index in (0, 1), "first or second exclusion")
    counter = Ref(f"heldRounds{index}", Kind.NONNEGATIVE)

    def status(value):
        return ok(mode="full", inBalancerRound=Kind.BOOLEAN, numBalancerRounds=value)

    yield routing.admin("balance.toggle", {"balancerStart": 1}, ok())
    yield routing.admin(ROUND, {"balancerStatus": 1}, status(Bind(counter.name, counter.kind)))
    poll = routing.admin(ROUND, {"balancerStatus": 1}, status(Advanced(counter)))
    yield replace(poll, pending=status(Metric(counter, 0)))
    yield routing.admin("balance.toggle", {"balancerStop": 1}, ok())
    yield routing.admin("balance.status", {"balancerStatus": 1}, ok(mode="off", numBalancerRounds=Advanced(counter)))


def program(order, *, restart=False):
    require(order in ORDERS and type(restart) is bool, "one release order")
    name = "pause_" + "_".join(order) + ("_restart" if restart else "")
    t = drain.prepare("both", True, restart, name=name)
    m, ranges = t.m, t.map
    for control in order:
        m.steps.append(switch(t.ns, control, False))
    m.steps.extend((dedicated_ranges.start(m.database), dedicated.listing("draining"),
                    *dedicated_ranges.pending(m.database)))
    if restart:
        m.steps.extend(replace(s, preserve=(auto.UUID.name,)) if s.reopen_before else s
                       for s in dedicated.restart("draining"))
        m.steps.append(routing.admin("balance.status", {"balancerStatus": 1}, ok(mode="off")))
        t.inspect()

    for index, control in enumerate(order):
        # One write on the donor and another on the populated recipient.
        for point in (-7 if not index else 20, 0):
            partitions.issue(m, {"update": m.collection, "updates": [{"q": {"_id": point},
                              "u": {"$inc": {"rank": 1}}}]})
        m.steps.extend(observed(index))
        t.inspect()
        stats.inspect(m, ranges, equal_sizes=True)
        m.steps.append(switch(t.ns, control, True))

    retained = tuple(d for k, d in m.state.data.items() if ranges.owner(k) == drain.LOCAL)
    start = Bind("released", Kind.WALL_TIME)
    m.steps.extend(auto.parameter(900, change=False))
    m.steps.extend((routing.admin(stats.CLOCK, {"hello": 1}, ok(localTime=start), member=True),
                    routing.admin("balance.toggle", {"balancerStart": 1}, ok()), drain.migrated("both")))
    for point in (-7, 20):
        ranges.move(drain.EAST, point=point)
    drain.inspect(t, True)
    stats.inspect(m, ranges, retained=retained, equal_sizes=True)
    end = WithinDelay(Ref(start.name, start.kind), 900_000)
    m.steps.append(routing.admin(stats.CLOCK, {"hello": 1}, ok(localTime=end), member=True))
    m.steps.append(owners.primary_row(m.database, drain.LOCAL))
    return History(name, m.finish().steps, replica.SHARDS)


def histories():
    return [program(order) for order in ORDERS]


def recovery():
    return program((MIGRATE, BALANCE), restart=True)
