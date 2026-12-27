"""Published pool populations and monitor timeouts with public CMAP events."""

from dataclasses import dataclass, field

from .terms import Bind, Contains, DifferentFrom, Distance, Kind, Ref, require


ERROR = "minPoolSize-error"
KEEP = "pool-clear-min-pool-size-error"
DESCRIPTION = "backpressure-server-description-unchanged-on-min-pool-size-population-error"
INTERRUPT = "interruptInUse-pool-clear"
CASES = ((ERROR, 0), (KEEP, 1), (DESCRIPTION, 0), *((INTERRUPT, i) for i in range(3)))
POPULATE = "client.pool_population"
SHUTDOWN = "client.pool_shutdown"
RETAIN = "client.pool_retain"
STABLE = "client.pool_description"
CANCEL = "client.pool_interrupt"
RETRY = "client.pool_retry"
WRITE = "client.pool_retry_write"
DATABASE = "sdam-tests"
COLLECTION = "interruptInUse"
WHERE = {"$where": "sleep(2000) || true"}
CHANGE = {"$set": {"a": "bar"}}
APPS = ("interruptInUse", "interruptInUseRetryable", "interruptInUseRetryableWrite")


@dataclass
class Pool:
    """Non-load-balanced, one application borrower, one monitor."""
    available: bool = False
    generation: int = 0
    borrower: tuple | None = None
    events: list = field(default_factory=list)

    def ready(self):
        if not self.available:
            self.available = True
            self.events.append({"poolReadyEvent": {}})

    def take(self, name, *, after=None):
        require(self.available and self.borrower is None, "ready idle pool")
        kind = DifferentFrom(Ref(after, Kind.POSITIVE)) if after else Kind.POSITIVE
        self.borrower = (name, self.generation)
        self.events.append({"connectionCheckedOutEvent": {"id": Bind(name, kind)}})

    def clear(self, interrupt):
        self.generation += 1
        if self.available:
            self.events.append({"poolClearedEvent": {"interruptInUseConnections": interrupt}})
            self.available = False

    def release(self):
        require(self.borrower is not None, "must have a checked out connection")
        name, generation = self.borrower
        identity = {"id": Ref(name, Kind.POSITIVE)}
        self.events.append({"connectionCheckedInEvent": identity})
        if generation != self.generation:
            self.events.append({"connectionClosedEvent": identity})
        self.borrower = None


@dataclass(frozen=True)
class Check:
    command: str
    request: dict
    rules: tuple
    expect: object


@dataclass(frozen=True)
class Program:
    name: str
    steps: tuple[Check, ...]
    profile: str
    suite: str
    index: int


def population(suite, index):
    shutdown = suite == ERROR
    app = "SDAMminPoolSizeError" if shutdown else "authErrorTest"
    options = {"appname": app, "minPoolSize": 10 if shutdown else 5, "serverMonitoringMode": "poll",
               "heartbeatFrequencyMS": 10000 if shutdown else 1000000}
    if shutdown:
        options["serverSelectionTimeoutMS"] = 1000
    else:
        options["maxConnecting"] = 1
    request = {"options": options, "skip": 3 if shutdown else 1,
               "fault": {"errorCode": 91} if shutdown else {"closeConnection": True}}
    pool = Pool()
    pool.ready()
    expect = {"skipped": request["skip"], "faults": Kind.POSITIVE}
    if shutdown:
        pool.clear(False)
        pool.ready()
        request.update(collection="sdam-minPoolSize-error", pings=[{"ping": {}}, {"ping": 1}])
        expect.update(unknown=True, pings=[False, True], state=pool.events)
        rule = SHUTDOWN
    else:
        expect["closed"] = Kind.POSITIVE
        if suite == KEEP:
            rule = RETAIN
            expect["state"] = pool.events
        else:
            rule = STABLE
            expect["changes"] = ["Standalone"]
    return Program("pool-events-" + suite, (Check("hello", request, (POPULATE, rule), Contains(expect)),),
                   "standalone", suite, index)


def pair(name, success):
    return [{"commandStartedEvent": {"commandName": name}},
            {"commandSucceededEvent" if success else "commandFailedEvent": {"commandName": name}}]


def interrupted(index):
    write = index == 2
    command = "update" if write else "find"
    options = {"connectTimeoutMS": 500, "heartbeatFrequencyMS": 500, "appname": APPS[index], "minPoolSize": 0,
               "retryWrites" if write else "retryReads": bool(index)}
    first = {"_id": 1}
    request = {"options": options, "collection": COLLECTION, "insert": first, "filter": WHERE,
               "times": 4, "fault": {"blockConnection": True, "blockTimeMS": 1500}}
    if write:
        request["update"] = CHANGE
    pool = Pool()
    pool.ready()
    pool.take("insert")
    pool.release()
    pool.take("interrupted")
    pool.clear(True)
    pool.release()
    commands = pair("insert", True) + pair(command, False)
    rules = [CANCEL]
    if index:
        rules.append(WRITE if write else RETRY)
        pool.ready()
        pool.take("replacement", after="interrupted")
        pool.release()
        commands += pair(command, True)
    cmap = [e for e in pool.events if "poolReadyEvent" not in e]
    final = [{**first, **(CHANGE["$set"] if write else {})}]
    expect = {"faults": Distance(1, request["times"]), "duringOperation": True,
              "monitorTimeout": True, "commands": commands, "cmap": cmap,
              "success": bool(index), "outcome": final}
    if index:
        expect["result"] = {"matched": 1} if write else final
    return Program(f"pool-events-interrupt-{index}", (Check(command, request, tuple(rules), expect),),
                   "replica", INTERRUPT, index)


def histories():
    return [interrupted(i) if suite == INTERRUPT else population(suite, i) for suite, i in CASES]
