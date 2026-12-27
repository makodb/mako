"""Paired change stream constraints on a replica set with cursor cleanup."""

from dataclasses import replace

from .operator_trials import WIRE, Subject, population, reject
from .stream_split import STAGE
from .streams import CURSOR
from .terms import Bind, Contains, Kind, Ref, Step, ok


WATCH = "$changeStream"
TOKEN = Ref("streamMark", Kind.TOKEN)
CLOCK = Ref("streamTime", Kind.LOGICAL_TIME)
HANDLE = Ref("streamID", Kind.LIVE_CURSOR)


def arguments():
    yield "position", [{"$match": {}}, {WATCH: {}}], "limits.watch_first", None
    yield "scope", [{WATCH: {"allChangesForCluster": True}}], "limits.watch_scope", None
    for label, operand in (("string", "invalid"), ("integer", 1), ("boolean", False),
                           ("array", [1, 2, "invalid", {"x": 1}])):
        yield label, [{WATCH: operand}], "limits.watch_document", (6188500, 50808)
    yield "unknown", [{WATCH: {"unexpected": 4}}], "limits.watch_document", 40415
    for label, mode, code in (("flag", True, 14), ("mode", "unrecognized", 2)):
        yield label, [{WATCH: {"fullDocument": mode}}], "limits.watch_after", code
    for label, mode in (("before_flag", True), ("before_mode", "updateLookup")):
        yield label, [{WATCH: {"fullDocumentBeforeChange": mode}}], "limits.watch_before", None
    for first, second, code in (("resumeAfter", "startAfter", 50865),
                                ("resumeAfter", "startAtOperationTime", 40674),
                                ("startAfter", "startAtOperationTime", 40674)):
        options = {first: TOKEN, second: CLOCK if second == "startAtOperationTime" else TOKEN}
        yield first + "_" + second, [{WATCH: options}], "limits.watch_conflict", code


def pair(m, target, tail, bad, rule, code):
    def command(pipeline):
        return {"aggregate": m.collection, "pipeline": pipeline, "cursor": {"batchSize": 0}, "$db": m.database}

    control = command([{WATCH: {}}, *tail])
    cursor = Contains({"id": Bind(HANDLE.name, Kind.LIVE_CURSOR), "ns": m.database + "." + m.collection,
                       "firstBatch": [], "postBatchResumeToken": Bind(TOKEN.name, Kind.TOKEN)})
    result = ok(cursor=cursor, operationTime=Bind(CLOCK.name, Kind.LOGICAL_TIME))
    rules = (*CURSOR, "stream.watch", "limits.watch_mark")
    if tail:
        rules = (*rules, "split.pipeline")
    m.steps.append(Step(rules, control, result))
    cleanup = Step((*WIRE, "cursor.kill"),
                   {"killCursors": m.collection, "cursors": [HANDLE], "$db": m.database},
                   ok(cursorsKilled=[HANDLE], cursorsNotFound=[], cursorsAlive=[], cursorsUnknown=[]))
    plan = reject(m, target, command(bad), (rule,), code)
    # Close before testing rejection so a failure cannot skip this obligation.
    return replace(plan, profile="replica", steps=(*plan.steps[:2], cleanup, *plan.steps[2:]))


def cases(*, driver):
    for condition, pipeline, rule, code in arguments():
        target = Subject("pipeline", WATCH, condition)
        m = population(target, [{"_id": 1}], driver=driver)
        yield pair(m, target, [], pipeline, rule, code)
    watch = {WATCH: {}}
    for label, bad, code in (("ordinary", [STAGE], 20), ("repeated", [watch, STAGE, STAGE], 7182802),
                             ("last", [watch, STAGE, {"$project": {"fullDocument": 0}}], 7182802)):
        target = Subject("pipeline", "$changeStreamSplitLargeEvent", label)
        m = population(target, [{"_id": 1}], driver=driver)
        yield pair(m, target, [STAGE], bad, "limits.split_placement", code)
