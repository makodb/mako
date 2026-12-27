"""Independent API and write concern checks within private deployment lifetimes."""

from dataclasses import replace

from . import (admission, analysis_command, certificates, concern_options, defaults, interrupt, lifecycle,
               node_admin, oplog, oplog_replay, query_analyzer, replica, rotation, routing, search_service,
               shard_analysis)
from .histories import read_all
from .locks import admin
from .placement import HASH, Placement
from .terms import BsonLimit, History, ok, require

SUITE = "operational-options"


def attempts(control):
    """Use separate requests so no other invalid option can satisfy either check."""
    req = control.request
    require(not control.start_before and not control.pending and not control.invalid_type and
            not control.sequence and not control.flags, "ordinary control")
    return (admission.strict(req), concern_options.unsupported(req, {"w": 1}, "wc.unsupported"))


def maintenance():
    identity = node_admin.version()
    confirm = node_admin.confirm()
    drop = node_admin.connections()
    strict, wc = attempts(drop)
    return History("options_admin", (identity, admission.strict(confirm.request), identity, confirm, identity,
                                      strict, identity, wc, identity, drop, identity))


def rotate():
    command, live = rotation.schedule(rotation.RENAME, False).steps
    denied = [replace(s, rules=(*s.rules, "log.isolate")) for s in attempts(command)]
    return History("options_rotate", (*denied, command, live), rotation.RENAME)


def reload():
    initial, command, held, fresh = certificates.schedule("replace").steps
    retained = certificates.probe("cert.retain")
    strict, wc = attempts(command)
    return History("options_reload", (initial, strict, held, retained, wc, held, retained,
                                      command, held, fresh), replica.CERTS)


def stop():
    command = lifecycle.terminate()
    live = admin("server.ping", {"ping": 1}, ok())
    strict, wc = attempts(command)
    return History("options_exit", (live, strict, live, wc, live, command), lifecycle.PROFILE)


def cancel():
    plan = interrupt.interrupted()
    before, later = plan.steps[:5], plan.steps[7:]
    cancel, worker = plan.steps[5:7]
    require(cancel.command == "killOp" and worker.start_before == 4, "owned interrupted write")
    strict, wc = attempts(cancel)
    live = interrupt.snapshot(cancel.request["op"])
    extra = (strict, live, wc, live)
    finish = replace(worker, start_before=worker.start_before + len(extra))
    return replace(plan, name="options_interrupt", steps=(*before, *extra, cancel, finish, *later))


def search():
    s = search_service
    db = "search_peer_options"
    steps = list(s.seed(db))
    for cmd, reply in (({"createSearchIndexes": s.COLL, "indexes": [{"definition": s.TEXT}]},
                        {"indexesCreated": [s.DEFAULT]}),
                       ({"updateSearchIndex": s.COLL, "id": s.DEFAULT["id"],
                         "definition": {**s.TEXT, "storedSource": True}}, {}),
                       ({"dropSearchIndex": s.COLL, "id": s.DEFAULT["id"]}, {})):
        rule = "create" if reply else "modify"
        command = s.call(db, rule, cmd, ok(**reply), s.management(db, cmd, reply))
        for failure in attempts(command):
            steps.append(s.Exchange(failure.rules, failure.request, failure.expect, peer=()))
        steps.append(command)
    return History(db, tuple(steps), s.PROFILE)


def analysis():
    m = shard_analysis.fixture("options", "replica", prefix="wire_")
    rows = list(m.state.data.values())
    control = analysis_command.command(m.database + "." + m.collection, "code", rows, readWriteDistribution=False)
    for step in (*attempts(control), control):
        m.steps.append(step)
        analysis_command.readback(m)
    return m.finish()


def sampling():
    s = query_analyzer.Sampling("options")
    s.configure(query_analyzer.full(2.0))
    s.configure(query_analyzer.full(1.0))
    change = s.m.steps.pop()
    s.m.steps.extend((*attempts(change), change))
    s.configure(query_analyzer.OFF)
    return s.m.finish()


def db_defaults():
    m = defaults.configured("options").model
    command = m.steps[0]
    m.steps.insert(0, admission.strict(command.request))
    return m.finish()


def local_log():
    body = {"msg": "api_v1_oplog_choice"}
    command = oplog.note(1, body)
    return History("options_note", (oplog.lookup(body), admission.strict(command.request), oplog.lookup(body),
                                    command, oplog.lookup(body, "afterNote")), "replica")


def replay():
    plan = oplog_replay.replay(oplog_replay.start("options"), "empty", [], ok(), [oplog_replay.FIRST])
    write, control, after = plan.steps
    return replace(plan, steps=(write, admission.strict(control.request), after, control, after))


def sharding():
    p = Placement("options")
    p.shard(HASH)
    p.insert((1, 1), (2, 2), (3, 3))
    p.distribution()
    bounds = [{"code": key} for key in (BsonLimit.MIN_KEY, BsonLimit.MAX_KEY)]
    clear = routing.admin("chunk.clear_full", {"clearJumboFlag": p.ns, "bounds": bounds}, ok())
    p.m.steps.extend((*attempts(clear), clear))
    # No failed resharding or cleanup operation. Check admission on
    # this owned namespace and verify both metadata and contents.
    p.m.steps.extend(admission.router_options({"cleanupReshardCollection": p.ns}))
    p.distribution()
    read_all(p.m)
    return p.finish()


def histories():
    for build in (maintenance, rotate, reload, stop, cancel, search, analysis, sampling,
                  db_defaults, local_log, replay, sharding):
        yield build()
