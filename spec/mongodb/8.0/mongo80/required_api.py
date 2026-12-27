"""Require an API declaration across command, cursor and transaction boundaries."""

from . import owners, replica, routing, secure, sessions, stable, stable_client
from .client import Client, ClientHistory
from .operator_trials import WIRE, failure
from .terms import Bag, Bind, Contains, FreshPassword, History, Kind, Long, Number, Ref, Step, ok, require, same_pattern


SUITE = "required-api"
PREFIX = "required_api_"
LIMIT = 498870
V1 = stable.V1
DB = "contract"
COLL = "requiredRows"
NS = DB + "." + COLL
ROWS = [{"_id": i, "a": i + 1} for i in range(3)]
MODE = "api.require_switch"
PING = "api.require_ping"
WRITE = "api.require_data"
ROLE = "api.require_roles"
CURSOR = "api.require_cursor"
TXN = "api.require_transaction"
MEMBER = "api.require_member"
ACCESS = "client.required_access"
SESSION = "client.required_session"


def parameter(value):
    require(type(value) is bool, "boolean API requirement")
    return {"setParameter": 1, "requireApiVersion": value}


def command(rule, body, expected, *, db="admin", api=True):
    require(not set(body).intersection(("$db", *stable.API_KEYS)), "separate API version")
    return Step((*WIRE, rule), {**body, **(V1 if api else {}), "$db": db}, expected)


def omitted(rule, body, *, db="admin"):
    return command(rule, body, failure(LIMIT), db=db, api=False)


def cursor(number=None):
    txn = {} if number is None else {"lsid": {"id": sessions.UNUSED}, "txnNumber": Long(number),
                                     "autocommit": False}
    start = {"startTransaction": True, "stmtId": 0} if txn else {}
    body = {"find": COLL, "sort": {"_id": 1}, "batchSize": 1, **txn, **start}
    if number == 1:
        yield omitted(TXN, {**body, "txnNumber": Long(0)}, db=DB)
    handle = Ref("requiredCursor" + str(number or 0), Kind.LIVE_CURSOR)
    reply = Contains({"ns": NS, "id": Bind(handle.name, handle.kind), "firstBatch": ROWS[:1]})
    yield command(TXN if txn else CURSOR, body, ok(cursor=reply), db=DB)
    more = {"getMore": handle, "collection": COLL, "batchSize": 3, **txn}
    if txn:
        more["stmtId"] = 1
    rule = TXN if txn else CURSOR
    yield omitted(rule, more, db=DB)
    batch = Contains({"ns": NS, "id": Long(0), "nextBatch": ROWS[1:]})
    yield command(rule, more, ok(cursor=batch), db=DB)
    if txn:
        end = "commitTransaction" if number == 1 else "abortTransaction"
        terminal = {end: 1, **txn}
        yield omitted(TXN, terminal)
        yield command(TXN, terminal, ok())


def history(profile):
    require(profile in ("standalone", "replica", replica.ROUTER), "ordinary command endpoint")
    concern = {} if profile == "standalone" else {"writeConcern": {"w": "majority"}}
    ping = {"ping": 1}
    read = {"getParameter": 1, "requireApiVersion": 1}
    steps = [
        command(MODE, read, ok(requireApiVersion=False), api=False),
        command(PING, ping, ok(), api=False),
        command(MODE, parameter(True), ok(), api=False),
        command(MODE, read, ok(requireApiVersion=True)),
        omitted(PING, ping),
        command(PING, ping, ok()),
        routing.admin(PING, {**ping, "apiVersion": "not a real API version"}, stable.error("api.version")),
        command(WRITE, {"create": COLL, **concern}, ok(), db=DB),
        command(WRITE, {"insert": COLL, "documents": ROWS, **concern}, ok(n=Number(3, True)), db=DB),
        command(ROLE, {"createRole": "requiredRole", "privileges": [], "roles": [], **concern}, ok()),
        command(ROLE, {"dropRole": "requiredRole", **concern}, ok()),
        *cursor(),
    ]
    if profile != "standalone":
        steps.extend(cursor(1))
        steps.extend(cursor(2))
    steps.extend((command(MODE, parameter(False), ok()), command(PING, ping, ok(), api=False),
                  command(MODE, read, ok(requireApiVersion=False), api=False)))
    return History(PREFIX + profile, tuple(steps), profile)


def members():
    steps = []
    for data in (False, True):
        for body, expected in ((parameter(True), failure(None)), ({"ping": 1}, ok())):
            step = routing.admin(MEMBER, body, expected, member=not data)
            steps.append(owners.DataStep(**vars(step)) if data else step)
    return History(PREFIX + "members", tuple(steps), replica.SHARDS)


def ordinary():
    """The parameter is not part of an ordinary production server's interface."""
    label = "api.require_disabled"
    read = {"getParameter": 1, "requireApiVersion": 1}
    steps = (routing.admin(label, read, failure(72)), routing.admin(label, parameter(True), failure(72)),
             routing.admin(label, read, failure(72)), routing.admin(label, {"ping": 1}, ok()))
    return History(PREFIX + "ordinary", steps)


def histories():
    yield ordinary()
    for profile in ("standalone", "replica", replica.ROUTER):
        yield history(profile)
    yield members()


def authenticated():
    # Enable from one connection. Configure the next client before any
    # network operation, including the authentication handshake.
    a = secure.Access()
    a.bootstrap()
    user = "required"
    roles = [{"role": "hostManager", "db": "admin"}, {"role": "readWrite", "db": DB}]
    a.send(ACCESS, "admin", {"createUser": user, "pwd": FreshPassword(), "roles": roles,
                             "mechanisms": [secure.SHA256]}, ok())
    a.login("admin", user)
    a.send(ACCESS, "admin", parameter(True), ok())
    a.send(ACCESS, "admin", {"ping": 1}, failure(LIMIT), allowed=False)
    a.login("admin", user)
    config = {"version": "1"}
    a.record(stable_client.configure(config))

    def versioned(body, result):
        a.send(SESSION, "admin", body, result)
        a.calls[-1] = stable_client.annotate(a.calls[-1], config)

    auth = Contains({"authenticatedUsers": [{"user": user, "db": "admin"}],
                     "authenticatedUserRoles": Bag(roles)})
    versioned({"connectionStatus": 1}, ok(authInfo=auth))
    versioned({"ping": 1}, ok())
    c = Client("required")
    c.insert(ROWS, many=True)
    c.find({}, sort={"_id": 1}, batchSize=2)
    c.aggregate([{"$sort": {"_id": -1}}], batchSize=2)
    c.update({"_id": 1}, {"$inc": {"a": 10}})
    c.delete({"_id": 2})
    c.find({}, sort={"_id": 1})
    for call in c.calls:
        a.record(stable_client.annotate(call, config))
    versioned(parameter(False), ok())
    a.login("admin", user)
    a.send(ACCESS, "admin", {"ping": 1}, ok())
    return ClientHistory("driver-" + PREFIX + "auth", tuple(a.calls), "secure")


def selected(plan):
    return plan.name.removeprefix("driver-").startswith(PREFIX)


def approved(plan):
    if plan.profile == "secure":
        return same_pattern(plan, authenticated())
    return any(p.name == plan.name and same_pattern(p, plan) for p in histories())


def isolated(group):
    if not group or not approved(group[-1]):
        return False
    setup = {"replica": replica.bootstrap, replica.ROUTER: routing.bootstrap, replica.SHARDS: owners.bootstrap}
    build = setup.get(group[-1].profile)
    return same_pattern(list(group[:-1]), [build()] if build else [])
