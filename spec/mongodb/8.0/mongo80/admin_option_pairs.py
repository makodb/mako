"""Single-voter administration with frozen before and after observations."""

from dataclasses import replace

from . import defaults, maintenance, node_admin, oplog, replica, routing, topology, write_block
from .histories import read_all
from .model import Model
from .operator_trials import failure
from .option_pairs import monitored, rejection
from .terms import History, Number, Step, ok, require


SUITE = "admin-option-types"
PREFIX = "admin_type_"
CONFIG = PREFIX + "config"
FORCE = PREFIX + "config_force"
SCOPE = {"appendOplogNote": ("data",), "replSetResizeOplog": ("size", "minRetentionHours"),
         "replSetGetConfig": ("commitmentStatus",), "replSetReconfig": ("force", "maxTimeMS"),
         "setDefaultRWConcern": ("defaultReadConcern", "defaultWriteConcern", "writeConcern"),
         "setUserWriteBlockMode": ("global", "reason"),
         "autoCompact": ("freeSpaceTargetMB", "runOnce"), "dropConnections": ("hostAndPort",)}


def malformed(control, path):
    require(path in SCOPE[control.command], "single listed administrative option")
    return rejection(routing.WIRE, control.request, path, "option.admin_type")


def note(label):
    data = {"msg": label, "job": {"step": 2, "values": [1, "one", True]}}
    control = oplog.note(1, data)
    steps = [oplog.lookup(data), malformed(control, "data"), oplog.lookup(data), control, oplog.lookup(data, "saved")]
    return History(label, tuple(steps), "replica")


def resize(label):
    control = oplog.resize(size=1024.0, hours=2.5)
    before = (oplog.capacity(replica.OPLOG_MB), oplog.retention(1.5))
    steps = [oplog.resize(hours=1.5), *before]
    for bad in (malformed(control, "size"), malformed(control, "minRetentionHours"),
                oplog.resize(size=989.0, hours=2.5), oplog.resize(size=1024.0, hours=-1.0)):
        steps.extend((bad, *before))
    steps.extend((control, oplog.capacity(1024), oplog.capacity(1024, scale=1), oplog.retention(2.5)))
    return History(label, tuple(steps), "replica")


def config(label):
    p = topology.Primary(label)
    p.confirm()
    p.config(False)
    p.config(True)
    steps = p.model.steps
    control = steps.pop()
    p.config(False)
    unchanged = steps.pop()
    steps.extend((malformed(control, "commitmentStatus"), unchanged, control))
    p.reconfigure(region="east")
    change = steps.pop()
    steps.extend((malformed(change, "maxTimeMS"), control, change))
    p.confirm()
    p.config(True)
    p.status()
    read_all(p.model)
    return p.model.finish()


def config_force(label):
    """Freeze both versions before testing force on a separate private voter."""
    p = topology.Primary(label)
    p.confirm()
    p.config(True)
    p.config(True)
    steps = p.model.steps
    before = steps.pop()
    p.reconfigure(region="east")
    change = steps.pop()
    steps.extend((malformed(change, "force"), before, change))
    p.config(True)
    return p.model.finish()


def concerns(label):
    d = defaults.Defaults(label)
    d.set(read={"level": "local"}, write={"w": 1}, majority=True)
    d.get()
    d.get()
    steps = d.model.steps
    before = steps.pop()
    d.set(read={"level": "majority"}, write={"w": "majority", "wtimeout": 3000}, majority=True)
    control = steps.pop()
    for key in SCOPE[control.command]:
        steps.extend((malformed(control, key), before))
    for key, change in (("defaultReadConcern", {"level": "linearizable"}), ("defaultWriteConcern", {"w": 0})):
        body = {**control.request, key: change}
        steps.extend((Step((*routing.WIRE, "defaults.invalid"), body, failure(None)), before))
    steps.append(control)
    d.get()
    d.get(cached=True)
    d.insert(1)
    read_all(d.model)
    return d.model.finish()


def block(label):
    m = Model(label, "items", label, profile="replica")
    m.issue({"insert": m.collection, "documents": [{"_id": 1}]})
    state = write_block.Barrier()

    def change(enabled, reason):
        cmd, result, rule = state.transition(enabled, reason)
        return Step((*routing.WIRE, "block." + rule), cmd, result)

    bad = change(True, "Other")
    control = change(True, write_block.DISK)
    for step in (malformed(control, "global"), malformed(control, "reason"), replace(bad, expect=failure(None))):
        m.steps.append(step)
        read_all(m)
    m.steps.append(control)
    conflict = change(True, write_block.MIGRATION)
    m.steps.append(replace(conflict, expect=failure(20)))
    read_all(m)
    m.steps.append(change(False, write_block.DISK))
    m.issue({"insert": m.collection, "documents": [{"_id": 2}]})
    read_all(m)
    return m.finish()


def compact(label):
    b = maintenance.Background(label, driver=True)
    b.start(once=True)
    control = b.model.steps.pop()
    for key in SCOPE["autoCompact"]:
        b.model.steps.append(malformed(control, key))
        read_all(b.model)
    lower = {**control.request, "freeSpaceTargetMB": 0}
    b.model.steps.append(Step((*routing.WIRE, "option.compact_minimum"), lower, failure(None)))
    read_all(b.model)
    b.model.steps.append(control)
    maintenance.observe(b.model)
    return b.model.finish()


def connections(label):
    control = node_admin.connections()
    before = node_admin.version()
    bad = {**control.request, "hostAndPort": "localhost"}
    string = Step((*routing.WIRE, "admin.hosts"), bad, failure(None), invalid_type="hostAndPort")
    steps = [before, malformed(control, "hostAndPort"), before, string, before, control, before]
    return History(label, tuple(steps))


def independent(plan, index):
    step = plan.steps[index - 1]
    if plan.name in (FORCE, "driver-" + FORCE):
        # Both requests use the original binding. No later reply can
        # affect a request or change the expected version.
        return index in (3, 4, 5)
    if not step.request or step.command not in SCOPE:
        return False
    fields = step.expect.fields
    return fields.get("success") is False or fields.get("ok") == Number(0)


def history(factory, *, driver):
    tag = PREFIX + factory.__name__
    plan = replace(factory(("c_" if driver else "w_") + tag), name=tag)
    return monitored(plan, "client.admin_option") if driver else plan


def histories(*, driver):
    for factory in (note, resize, config, config_force, concerns, block, compact, connections):
        yield history(factory, driver=driver)
