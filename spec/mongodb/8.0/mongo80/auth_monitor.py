"""Seven authenticated discovery and connection pool observations on standalone MongoDB."""

from . import auth_retries as auth, pool_events, replica
from .terms import Bag, Number, require

SUITE = "authentication-monitoring"
PROFILE = replica.AUTH_SINGLE
ROOT = "server_discovery_and_monitoring/unified/"
CLEAR, CLOSED, READY = "poolClearedEvent", "connectionClosedEvent", "poolReadyEvent"
DESCRIPTION = "serverDescriptionChangedEvent"
UNKNOWN = {DESCRIPTION: {"newDescription": {"type": "Unknown"}}}
AUTH = "client.fault_auth_discovery"
ORDER = "client.fault_auth_checkout"
FILL = "client.fault_auth_population"
ERRORS = {
    "auth-error": ("authErrorTest", {"errorCode": 18}),
    "auth-misc-command-error": ("authMiscErrorTest", {"errorCode": 1}),
    "auth-network-error": ("authNetworkErrorTest", {"closeConnection": True}),
    "auth-network-timeout-error": ("authNetworkTimeoutErrorTest", {"blockConnection": True, "blockTimeMS": 500}),
    "auth-shutdown-error": ("authShutdownErrorTest", {"errorCode": 91}),
}
CHECKOUT = "pool-clear-checkout-error"
BACKGROUND = "pool-clear-min-pool-size-error"
ALL = (*ERRORS, CHECKOUT, BACKGROUND)
SEED = [{"_id": 1}, {"_id": 2}]
DENIED = [{"_id": 3}, {"_id": 4}]
RETRY = [{"_id": 5}, {"_id": 6}]


def program(name):
    require(name in ALL, "authenticated discovery case")
    app, action = ERRORS.get(name, ERRORS["auth-error"])
    data = {"failCommands": ["saslContinue"], "appName": app, **action}
    control = {"configureFailPoint": "failCommand", "mode": {"times": 1}, "data": data}
    opts = {"appname": app, "retryWrites": False}
    req = {"control": control, "disable": {"configureFailPoint": "failCommand", "mode": "off"}}
    expected = {"enabled": True, "disabled": True, "faults": Number(1, True)}
    if name == BACKGROUND:
        rule = FILL
        opts = {"appname": app, "minPoolSize": 1}
        observe = [READY, CLEAR, CLOSED]
        waits = [{key: {}} for key in observe]
        cmd = "hello"
    elif name == CHECKOUT:
        rule = ORDER
        observe = [auth.CHECKOUT, CLEAR, CLOSED]
        waits = [{CLEAR: {}}, {CLOSED: {}}]
        req.update(database="foo", collection="bar", rejected=DENIED)
        expected.update(rejected=True, events=[{key: {}} for key in observe], after=[])
        cmd = "insert"
    else:
        rule = AUTH
        if name == "auth-network-timeout-error":
            opts.update(connectTimeoutMS=250, socketTimeoutMS=250)
        observe = [auth.START, DESCRIPTION, CLEAR]
        waits = [UNKNOWN, {CLEAR: {}}]
        collection = "auth-misc-error" if name == "auth-misc-command-error" else name
        req.update(database="sdam-tests", collection=collection, initial=SEED, rejected=DENIED, recovered=RETRY)
        sent = {"insert": collection, "documents": RETRY}
        event = {auth.START: {"command": sent, "commandName": "insert", "databaseName": req["database"]}}
        expected.update(rejected=True, recovered=True, unknown=1, cleared=1,
                        events=[event], after=Bag(SEED + RETRY))
        cmd = "insert"
    req.update(options=opts, observe=observe, waits=waits)
    expected["waited"] = waits
    return pool_events.Program("auth-monitor-" + name, (pool_events.Check(cmd, req, (rule,), expected),),
                               PROFILE, ROOT + name, 0)


def histories():
    return [program(name) for name in ALL]
