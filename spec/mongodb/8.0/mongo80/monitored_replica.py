"""Check rejected changes and subsequent majority writes on an initialized primary."""

from dataclasses import replace

from . import api_strict_fields as api, operator_trials, replica, topology
from .histories import read_all
from .terms import require


SUITE = "monitored-replica"
CLIENT = "client.admin_replica"
INITIALIZED = "replica.repeated_init"
COMMANDS = ("replSetInitiate", "replSetAbortPrimaryCatchUp", "replSetMaintenance", "replSetSyncFrom")


def checks():
    spec = replica.bootstrap().steps[0].request["replSetInitiate"]
    rejected = operator_trials.failure(23)
    repeated = replace(rejected, fields={**rejected.fields, "codeName": "AlreadyInitialized"})
    yield INITIALIZED, {"replSetInitiate": spec}, repeated
    yield "voter.idle", {"replSetAbortPrimaryCatchUp": 1}, operator_trials.failure(None)
    for flag in (True, False):
        yield "topology.maintenance", {"replSetMaintenance": flag}, operator_trials.failure(None)
    yield "topology.sync", {"replSetSyncFrom": replica.MEMBER}, operator_trials.failure(None)


def history(*, driver):
    name = "repeat_primary_" + ("client" if driver else "wire")
    p = topology.Primary(name)
    p.confirm()
    p.config(True)
    for rule, cmd, result in checks():
        p.admin(rule, cmd, result)
        p.config(True)
        p.status()
        p.hello()
        p.confirm()
    read_all(p.model)
    plan = p.model.finish()
    require(plan.profile == "replica", "isolated initialized member")
    return api.configured(plan, CLIENT, None) if driver else plan
