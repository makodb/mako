"""Community standalone stage validation without a replica set, router, or search service."""
from bson import Binary, Decimal128, Int64, Timestamp
from pymongo.errors import OperationFailure

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline

DB = "stage_deployment_probe"
CHANGE = "$changeStream"
SPLIT = "$changeStreamSplitLargeEvent"
STAGES = [CHANGE, SPLIT, "$shardedDataDistribution", "$rankFusion", "$search",
          "$searchMeta", "$vectorSearch", "$listSearchIndexes"]
TYPES = [None, False, True, 0, Int64(2), 1.25, Decimal128("3.5"), [], [1], "bad", Binary(b"test"), {}, {"x": 1}]
SETUP = [{"dropDatabase": 1}, {"insert": "c", "documents": [{"_id": 1, "k": 1}]},
         {"create": "v", "viewOn": "c", "pipeline": []}]


def stream_fields():
    for key in ["fullDocument", "fullDocumentBeforeChange"]:
        for value in [*TYPES, "off", "default", "whenAvailable", "required", "updateLookup", "on", ""]:
            yield {key: value}
    for key in ["showExpandedEvents", "showMigrationEvents", "allChangesForCluster", "showSystemEvents",
                "showRawUpdateDescription", "allowToRunOnConfigDB", "unknown", "showCommitTimestamp",
                "startAtOperationTime", "resumeAfter", "startAfter"]:
        for value in [*TYPES, Timestamp(123, 4)]:
            yield {key: value}
    for key in ["resumeAfter", "startAfter"]:
        for token in [{"_data": v} for v in [None, {}, [], 1, "x", b"abc", ""]] + [
            {"_data": "xx", "_typeBits": b} for b in [None, {}, "x", 1, b"abc", Binary(b"hi", 8)]] + [
            {"foo": 1, "_data": "x"}, {"_data": "00", "_typeBits": b"", "extra": True}
        ]:
            yield {key: token}
    token = {"_data": "00"}
    yield {"startAfter": token, "resumeAfter": token}
    yield {"resumeAfter": token, "startAtOperationTime": Timestamp(123, 4)}
    yield {"showExpandedEvents": True, "unknown": 2}
    yield {"unknown": 2, "showExpandedEvents": True}
    yield {"allChangesForCluster": True, "showExpandedEvents": True}


def cases():
    for stage in STAGES:
        base = {stage: {}}
        for i, value in enumerate(TYPES):
            for target in [1, "c"]:
                for strict in [True, False]:
                    yield f"{stage}-value-{i}-{target}-{strict}", aggregate(
                        [{stage: value}], 1, target, apiVersion="1", apiStrict=strict), []
        for i, target in enumerate(["v", "missing", "system.views", "c", "a$b", "", ".x", "a\x00b"]):
            yield f"{stage}-target-{i}", aggregate([base], 0, target), []
        for i, options in enumerate([
            {"apiVersion": "1", "apiDeprecationErrors": True}, {"hint": "missing"}, {"allowDiskUse": True},
            {"collation": {"locale": "simple"}}, {"comment": "client"}, {"bypassDocumentValidation": False},
            *[{"writeConcern": value} for value in [None, {}, {"w": 1}]],
            *[{"readConcern": value} for value in [None, 1, {}, *[{"level": level} for level in [
                "invalid", "local", "majority", "available", "linearizable", "snapshot"]]]],
        ]):
            for j, operand in enumerate([{}, 1]):
                yield f"{stage}-option-{i}-{j}", aggregate([{stage: operand}], 1, "c", **options), []
        for i, pipeline in enumerate([
            [base, base], [base, {"$match": {}}], [{"$match": {}}, base], [base, {"$limit": -1}],
            [base, {"$invalid": None}], [{"$documents": [{}]}, base], [{"$facet": {"one": [base]}}],
            [{"$facet": {"one": [{stage: 1}]}}], [{"$unionWith": {"coll": "c", "pipeline": [base]}}],
            [{"$lookup": {"from": "c", "as": "hits", "pipeline": [base]}}],
            [{CHANGE: {}}, base], [base, {SPLIT: {}}],
        ]):
            for target in [1, "c"]:
                yield f"{stage}-stages-{i}-{target}", aggregate(pipeline, 1, target), []
    for i,value in enumerate([None, 1, {}, {"unknown": 1}, {"resumeAfter": {}}, {"showExpandedEvents": True}]):
        for j,extra in enumerate([{}, {"apiVersion": "1", "apiStrict": True}, {"readConcern": {"level": "local"}}]):
            yield f"view-{i}-{j}", aggregate([{CHANGE: value}], 1, "v", **extra), []
    for i, value in enumerate(stream_fields()):
        for strict in [False, True]:
            yield f"change-{i}-{strict}", aggregate([{CHANGE: value}], 0, "c", apiVersion="1", apiStrict=strict), []
    for i, pipeline in enumerate([
        [{"$search": {"text": {"query": "needle", "path": "k"}}}],
        [{"$vectorSearch": {"path": "v", "queryVector": [1, 2, 3], "index": "v", "limit": 1, "numCandidates": 4}}],
        [{"$searchMeta": {"count": {"type": "total"}, "exists": {"path": "x"}}}],
        [{"$listSearchIndexes": {"name": "items", "id": "12"}}],
        [{"$rankFusion": {"input": {"pipelines": {"a": [{"$sort": {"x": 1}}]}}}}],
    ]):
        yield f"ordinary-{i}", aggregate(pipeline, 1, "c"), []


def capture(address, client):
    return capture_pipeline(address, client, DB, SETUP, cases())


def deployment_stages_cases(addresses, client):
    checks = compare_pipeline(addresses, client, capture)
    for address in addresses:
        with client(address) as connection:
            db = connection[DB]
            for source in [connection, db, db.c]:
                for options in [{}, {"full_document": "updateLookup", "show_expanded_events": True}]:
                    try:
                        with source.watch(**options):
                            raise AssertionError("opened standalone change stream")
                    except OperationFailure as error:
                        assert error.code == 40573, error.details
            try:
                list(db.c.list_search_indexes())
                raise AssertionError("unexpected search service")
            except OperationFailure as error:
                assert error.code == 31082, error.details
    return checks + 7
