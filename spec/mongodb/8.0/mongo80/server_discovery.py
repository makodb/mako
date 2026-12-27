"""Install the published discovery fault before the first pool checkout."""

from dataclasses import replace

from . import fail_points, heartbeat_outage, replica, selection_logs, selection_outage, server_faults, server_routers
from . import retry_pool, server_recovery, topology_logs
from .terms import Advanced, Bind, Kind, Ref, require


SUITE = "discovery-faults"
CONTROL = "client.fault_discovery_control"
HEARTBEAT = "client.fault_heartbeat"
SELECTION = "client.fault_selection"
PROFILES = {"standalone": fail_points.PROFILE, "operation-id": fail_points.PROFILE,
            "replicaset": server_faults.PROFILE, "sharded": server_routers.PROFILE}
REQUIRED = {fail_points.PROFILE: "single", server_faults.PROFILE: "replicaset",
            server_routers.PROFILE: "sharded"}
CASES = {(selection_logs.ROOT + c.suite, c.index): c for c in selection_outage.CASES}
CASES.update({(topology_logs.ROOT + c.suite, 2): c for c in heartbeat_outage.CASES})


def profile(key):
    if key in server_recovery.CASES:
        return server_recovery.profile(server_recovery.CASES[key])
    return PROFILES[CASES[key].suite]


def compile_program(suite, index):
    if (suite, index) in server_recovery.CASES:
        return server_recovery.compile_program(suite, index)
    case = CASES[suite, index]
    plan, _ = case.compile()
    heartbeat = type(case) is heartbeat_outage.Case
    rule = HEARTBEAT if heartbeat else SELECTION
    profile = PROFILES[case.suite]
    owner = "setupClient" if heartbeat else "failPointClient"
    # Preserve each spelling in the published configuration.
    commands = ["hello", "isMaster" if heartbeat else "ismaster"]
    point = {"configureFailPoint": "failCommand", "mode": "alwaysOn",
             "data": {"failCommands": commands, "appName": plan.application, "closeConnection": True}}
    options = {"appName": plan.application,
               "directConnection": profile == fail_points.PROFILE and not heartbeat}
    if profile == server_faults.PROFILE:
        options["replicaSet"] = replica.SET_NAME
    if not heartbeat:
        options.update(heartbeatFrequencyMS=plan.heartbeat_ms, serverSelectionTimeoutMS=plan.selection_timeout_ms)
    calls = [replace(step, rules=(rule,)) for step in plan.steps]
    require(calls[0].request["api"] == "mongoc_client_pool_new_with_error"
            and calls[4].request["api"] == "mongoc_client_pool_pop"
            and calls[-1].request["api"] == "mongoc_client_pool_destroy", "one pool lifetime")
    calls[0] = replace(calls[0], request={**calls[0].request, "poolOptions": options})
    actor = replace(server_faults.actor(), rules=(rule,))

    def control(cmd, count):
        return replace(server_faults.control(cmd, count, shared=False), rules=(CONTROL,))

    before = Bind(server_faults.BASE, Kind.NONNEGATIVE)
    after = Advanced(Ref(server_faults.BASE, Kind.NONNEGATIVE))
    # Background scans may race the operation timeout. Require at least one entry
    # and destroy the pool before sampling the counter on the control client.
    steps = (actor, *calls[:4], control(point, before), *calls[4:], control(server_faults.OFF, after))
    return server_faults.Native("native-" + plan.name, steps, profile, plan.retry_writes, plan.retry_reads,
                                suite, index, int(heartbeat), owner)


def histories():
    for key in (*CASES, *server_recovery.CASES):
        yield compile_program(*key)


def matches(program):
    if type(program) is not server_faults.Native:
        return False
    key = program.suite, program.index
    return key in CASES or key in server_recovery.CASES or retry_pool.selected(program)
