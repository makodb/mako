from dataclasses import replace
import unittest
from unittest.mock import patch

import bsoncodec
import contract
import driver
from mongo80 import operator_trials as trials
from mongo80.terms import Long, Millis, Timestamp, Unsupported, Violation, check, resolve
import operator_usage
import run


def entries(plans, missed=None):
    for p in plans:
        for i, step in enumerate(p.steps, 1):
            yield step, (p.name, i) != missed, {"history": p.name, "step": i}


class ConstraintTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        plans = run.selected(trials.SUITE, None)
        cls.bson = {p.name: p for p in plans if p.name.startswith(trials.PREFIX)}
        cls.driver = {p.name.removeprefix("driver-"): p for p in plans if p.name.startswith("driver-")}

    def pair(self, suffix):
        return [rows[trials.PREFIX + suffix] for rows in (self.bson, self.driver)]

    def test_corresponding_cases_use_distinct_populations_and_one_named_failure(self):
        self.assertEqual(self.bson.keys(), self.driver.keys())
        for key, raw in self.bson.items():
            peer = self.driver[key]
            self.assertEqual(raw.profile, peer.profile)
            self.assertEqual([s.command for s in raw.steps], [s.command for s in peer.steps])
            if raw.steps[-3].command == "killCursors":
                self.assertEqual([s.command for s in raw.steps[:-2]], ["insert", "aggregate", "killCursors"])
            else:
                self.assertIn([s.command for s in raw.steps[:-3]],
                              [["insert"], ["insert", "createIndexes"], ["insert", "getParameter"],
                               ["insert", "listCollections"]])
            self.assertEqual(raw.steps[-2].subject, peer.steps[-2].subject)
            self.assertEqual(raw.steps[-2].subject.name, key)
            first_raw, first_peer = raw.steps[0].request, peer.steps[0].request
            self.assertNotEqual((first_raw["$db"], first_raw["insert"]),
                                (first_peer["database"], first_peer["command"]["insert"]))
            self.assertEqual(bsoncodec.encode({"rows": raw.steps[0].request["documents"]}),
                             bsoncodec.encode({"rows": peer.steps[0].request["command"]["documents"]}))
            self.assertEqual(raw.steps[-1].command, "find")
            self.assertEqual(peer.steps[-1].command, "find")
        selected = list(self.bson.values()) + list(self.driver.values())
        summary = operator_usage.audit(entries(selected))["constraints"]
        self.assertEqual(summary["roles"]["window"], {"cases": 131, "commandErrors": 131, "passedRaw": 131,
                                                       "passedC": 131, "passedBoth": 131, "forms": 32, "complete": 32})
        self.assertFalse(any(s.startswith("window ") for s in summary["withoutPair"]))
        self.assertEqual(summary["roles"]["group"], {"cases": 125, "commandErrors": 125, "passedRaw": 125,
                                                      "passedC": 125, "passedBoth": 125, "forms": 23, "complete": 23})
        self.assertEqual(summary["roles"]["expression"], {"cases": 1290, "commandErrors": 861, "itemErrors": 429,
                                                          "passedRaw": 1290, "passedC": 1290, "passedBoth": 1290,
                                                          "forms": 153, "complete": 153})
        self.assertEqual([s for s in summary["withoutPair"] if s.startswith("expression ")],
                         ["expression $vectorSearch"])
        shared = ("and", "avg", "literal", "max", "min", "or", "stdDevPop", "stdDevSamp", "sum", "toHashedIndexKey")
        self.assertEqual(summary["documentGrammarOnly"], ["expression $" + name for name in shared])
        self.assertEqual(summary["roles"]["update"], {"cases": 106, "itemErrors": 81, "commandErrors": 25,
                                                      "passedRaw": 106, "passedC": 106, "passedBoth": 106,
                                                      "forms": 22, "complete": 22})
        self.assertEqual(summary["roles"]["query"], {"cases": 137, "commandErrors": 137, "passedRaw": 137,
                                                      "passedC": 137, "passedBoth": 137, "forms": 39, "complete": 39})
        self.assertEqual(summary["roles"]["projection"], {"cases": 12, "commandErrors": 12, "passedRaw": 12,
                                                           "passedC": 12, "passedBoth": 12, "forms": 3, "complete": 3})
        self.assertEqual(summary["rootPlacement"], ["$eq", "$exists", "$gt", "$gte", "$lt", "$lte", "$ne", "$not"])
        self.assertEqual(summary["roles"]["pipeline"], {"cases": 207, "commandErrors": 206, "itemErrors": 1,
                                                       "passedRaw": 207, "passedC": 207, "passedBoth": 207,
                                                       "forms": 47, "complete": 47})
        self.assertEqual(summary["withoutPair"], ["expression $vectorSearch"])
        self.assertEqual(summary["incomplete"], [])

    def test_standalone_statistics_have_no_shard_and_a_bson_clock(self):
        examples = {"collStats": {"ns": None, "count": Long(1), "localTime": Millis(100)},
                    "indexStats": {"name": "_id_", "key": {"_id": 1},
                                   "accesses": {"ops": Long(0), "since": Millis(101)}}}
        for op, fields in examples.items():
            raw, _ = self.pair(f"pipeline_{op}_position")
            command = raw.steps[1].request
            batch = raw.steps[1].expect.fields["cursor"].fields["firstBatch"]
            row = {**fields, "host": "db.example:27017"}
            if op == "collStats":
                row["ns"] = command["$db"] + "." + command["aggregate"]
                wrong = [{"count": 0}, {"localTime": 100}, {"ns": "contract.other"}]
            else:
                wrong = [{"name": "other"}, {"accesses": {"ops": -1, "since": Millis(101)}},
                         {"accesses": {"ops": 0, "since": Long(101)}}]
            check(batch, [row], {})
            for patch in [*wrong, {"shard": "shard0"}, {"host": ""}]:
                self.assertRaises(Violation, check, batch, [{**row, **patch}], {})

    def test_active_operation_is_tagged_on_each_path(self):
        raw, client = self.pair("pipeline_currentOp_database")
        batch = raw.steps[1].expect.fields["cursor"].fields["firstBatch"]
        tag = raw.steps[1].request["comment"]
        other = client.steps[1].request["command"]["comment"]
        self.assertNotEqual(tag, other)
        row = {"op": "command", "active": True, "command": {"comment": tag}}
        check(batch, [row], {})
        for wrong in ([], [row, row], [{**row, "active": False}], [{**row, "command": {"comment": other}}]):
            self.assertRaises(Violation, check, batch, wrong, {})

    def test_live_watch_encodes_each_call_after_binding_and_refuses_a_substitute_plan(self):
        _, plan = self.pair("pipeline_changeStream_resumeAfter_startAtOperationTime")
        env = {}
        with patch.object(driver, "_live_calls", side_effect=lambda binary, uri, p, send: send):
            send = driver.live_watch_constraint(None, 22051, plan, env)
            self.assertEqual(bsoncodec.decode(send(1)), plan.steps[1].request)
            self.assertRaises(Violation, send, 2)
            self.assertRaises(Violation, send, 3)
            cmd = plan.steps[1].request["command"]
            token, time, handle = {"t": 2}, Timestamp(9 << 32), Long(792)
            batch = {"id": handle, "ns": "contract." + cmd["aggregate"], "firstBatch": [],
                     "postBatchResumeToken": token}
            opening = {"ok": 1, "cursor": batch, "operationTime": time}
            check(plan.steps[1].expect.fields["reply"], opening, env)
            self.assertEqual(bsoncodec.decode(send(2))["command"]["cursors"], [handle])
            args = bsoncodec.decode(send(3))["command"]["pipeline"][0]["$changeStream"]
            self.assertEqual(args, {"resumeAfter": token, "startAtOperationTime": time})
            env["streamID"] = Long(0)
            self.assertRaises(Violation, send, 2)
            for changed in (replace(plan, profile="standalone"), replace(plan, steps=plan.steps[:-1])):
                with self.assertRaisesRegex(ValueError, "registered change stream"):
                    driver.live_watch_constraint(None, 22051, changed, {})

    def test_watch_literal_errors_are_scoped_to_the_command_argument(self):
        for condition in ("integer", "string", "array", "boolean", "unknown"):
            raw, peer = self.pair("pipeline_changeStream_" + condition)
            expected = (40415,) if condition == "unknown" else (6188500, 50808)
            for code in (40415, 6188500, 50808, 14, 1):
                response = {"ok": 0, "code": code, "errmsg": "argument"}
                pattern = raw.steps[-2].expect
                driver_pattern = peer.steps[-2].expect.fields["reply"]
                for matcher in (pattern, driver_pattern):
                    if code in expected:
                        check(matcher, response, {})
                    else:
                        self.assertRaises(Violation, check, matcher, response, {})

    def test_stream_uses_its_live_handle_and_own_token(self):
        raw, client = self.pair("pipeline_changeStream_startAfter_startAtOperationTime")
        mark, time, handle = {"v": "opaque"}, Timestamp(1 << 32), Long(2**48)
        for plan in (raw, client):
            def request(index, env):
                body = resolve(plan.steps[index].request, env)
                return body["command"] if plan is client else body

            def reply(index):
                pattern = plan.steps[index].expect
                return pattern.fields["reply"] if plan is client else pattern

            control = request(1, {})
            batch = {"ns": "contract." + control["aggregate"], "firstBatch": [], "id": handle,
                     "postBatchResumeToken": mark}
            result = {"ok": 1.0, "operationTime": time, "cursor": batch}
            env = {}
            check(reply(1), result, env)
            self.assertEqual(request(2, env)["cursors"], [handle])
            killed = {"ok": 1, "cursorsKilled": [handle], "cursorsAlive": [],
                      "cursorsNotFound": [], "cursorsUnknown": []}
            check(reply(2), killed, env)
            for wrong in ({"cursorsKilled": []}, {"cursorsKilled": [Long(4)]}, {"cursorsAlive": [handle]}):
                self.assertRaises(Violation, check, reply(2), {**killed, **wrong}, env)
            options = request(3, env)["pipeline"][0]["$changeStream"]
            self.assertEqual(options, {"startAfter": mark, "startAtOperationTime": time})
            for bad in ({"id": Long(0)}, {"id": 1}, {"postBatchResumeToken": {}}, {"firstBatch": [{}]}):
                bindings = {}
                self.assertRaises(Violation, check, reply(1), {**result, "cursor": {**batch, **bad}}, bindings)
                self.assertEqual(bindings, {})
            self.assertFalse(run.independent_tail(plan, 3))
            self.assertTrue(run.independent_tail(plan, 4))
            stats = operator_usage.audit(entries([raw, client], (plan.name, 3)))["constraints"]
            self.assertEqual(stats["withoutPass"], ["pipeline $changeStream"])

    def test_split_requires_watch_cleanup_and_placement_code(self):
        for condition, code in (("last", 7182802), ("ordinary", 20), ("repeated", 7182802)):
            raw, peer = self.pair("pipeline_changeStreamSplitLargeEvent_" + condition)
            self.assertEqual(raw.steps[-2].expect.fields["code"], code)
            self.assertEqual(peer.steps[-2].expect.fields["error"].fields["code"], code)
            for plan in (raw, peer):
                truncated = replace(plan, steps=(*plan.steps[:2], *plan.steps[3:]))
                pair = [truncated, raw if plan is peer else peer]
                with self.assertRaisesRegex(ValueError, "closing the live control"):
                    operator_usage.audit(entries(pair))

    def test_zero_skip_is_a_release_success_with_a_separate_public_rejection(self):
        for label, count in (("zero", 2), ("zero_long", 20)):
            raw, client = self.pair("pipeline_skip_" + label)
            op, call = raw.steps[1], client.steps[1]
            rows = raw.steps[0].request["documents"]
            self.assertEqual(len(rows), count)
            self.assertEqual(op.review.rule, "limits.positive_skip")
            self.assertEqual(call.review.rule, "client.positive_skip")
            self.assertTrue(contract.independent_review(call))
            self.assertEqual(raw.steps[2].expect.fields["code"], 5107200)
            self.assertIs(type(op.request["pipeline"][1]["$skip"]), Long if count == 20 else int)
            batch = op.expect.fields["cursor"].fields["firstBatch"]
            check(batch, rows, {})
            self.assertRaises(Violation, check, batch, rows[1:], {})
            self.assertRaises(Violation, check, batch, rows[::-1], {})
            reply = {"ok": 0, "code": 22, "errmsg": "failed"}
            check(op.review.expect, reply, {})
            self.assertRaises(Violation, check, op.expect, reply, {})
            error = {"domain": "server", "code": 22, "message": "failed"}
            event = {"name": "aggregate", "database": "contract", "command": call.request["command"]}
            actual = {"success": False, "events": [event], "reply": reply, "error": error}
            check(call.review.expect, actual, {})
            self.assertRaises(Violation, check, call.expect, actual, {})
            bad = {**actual, "error": {**error, "code": 23}}
            self.assertRaises(Violation, check, call.review.expect, bad, {})
            wrong = replace(call, review=replace(call.review, rule="client.maintenance"))
            self.assertFalse(contract.independent_review(wrong))

    def test_signed_count_boundaries(self):
        from mongo80.aggregation import pipeline
        rows = [{"_id": 1}, {"_id": 2}]
        for name, code, wanted in (("skip", 5107200, []), ("limit", 5107201, rows)):
            raw, peer = self.pair(f"pipeline_{name}_overflow")
            maximum = raw.steps[1].request["pipeline"][-1]["$" + name]
            self.assertIs(type(maximum), Long)
            self.assertEqual(maximum, 2**63 - 1)
            self.assertEqual(pipeline(rows, [{"$" + name: maximum}], set(), ordered=True), wanted)
            self.assertEqual(raw.steps[-2].expect.fields["code"], code)
            self.assertEqual(peer.steps[-2].expect.fields["error"].fields["code"], code)
            for invalid in (float(2**64), -1, Long(-1), True, 1.2, 2**31):
                self.assertRaises(Unsupported, pipeline, rows, [{"$" + name: invalid}], set(), ordered=True)
        self.assertRaises(Unsupported, Long, 2**63)
        self.assertRaises(Unsupported, pipeline, rows, [{"$limit": Long(0)}], set(), ordered=True)

    def test_fusion_needs_enabled_flags_and_a_ranked_control(self):
        raw, peer = self.pair("pipeline_rankFusion_unionWith_lookup")
        flags = ("featureFlagRankFusionBasic", "featureFlagRankFusionFull")
        valid = {"ok": 1, "featureCompatibilityVersion": {"version": "8.0"},
                 **{key: {"value": True} for key in flags}}
        check(raw.steps[1].expect, valid, {})
        for key in flags:
            self.assertRaises(Violation, check, raw.steps[1].expect, {**valid, key: {"value": False}}, {})
        batch = raw.steps[2].expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual([r["_id"] for r in batch], [1, 3, 4, 5, 2])
        self.assertEqual(raw.steps[3].expect.fields["code"], 11178500)
        for plan in (raw, peer):
            self.assertEqual(plan.profile, "rank-fusion")
            missed = operator_usage.audit(entries([raw, peer], (plan.name, 2)))["constraints"]
            self.assertEqual(missed["withoutPass"], ["pipeline $rankFusion"])
            no_flags = replace(plan, steps=(plan.steps[0], *plan.steps[2:]))
            with self.assertRaisesRegex(ValueError, "explicit flag check"):
                operator_usage.audit(entries([no_flags, peer if plan is raw else raw]))

    def test_weight_name_error_depends_on_count(self):
        for name, code in (("misnamed", 9967500), ("extra", 9460301),
                           ("negative", 9460300), ("numeric", 13118)):
            raw, peer = self.pair("pipeline_rankFusion_" + name)
            self.assertEqual(raw.steps[-2].expect.fields["code"], code)
            self.assertEqual(peer.steps[-2].expect.fields["error"].fields["code"], code)

    def test_search_exchange_requires_catalog_identity_and_two_text_batches(self):
        import search_target
        from mongo80 import search_service as service
        from mongo80.terms import Binary

        raw, client = self.pair("pipeline_search_late")
        for plan in (client, raw):
            request = plan.steps[0].request
            coll = request.get("command", request)["insert"]
            self.assertEqual(plan.profile, "search-peer")
            script = search_target.Script()
            dispatch = script.constraint if plan is client else script.exchange
            _, catalog, stage, bad, read = plan.steps
            self.assertEqual(catalog.command, "listCollections")
            identifier = Binary(bytes(range(16)), 4)
            definition = {"type": "collection", "name": coll, "info": {"uuid": identifier}}
            reply = {"ok": 1, "cursor": {"id": Long(0), "ns": "contract.$cmd.listCollections",
                                         "firstBatch": [definition]}}
            env = {}
            check(catalog.expect.fields["reply"] if plan is client else catalog.expect, reply, env)
            request = {"search": coll, "query": service.QUERY, "collectionUUID": identifier, "$db": "contract"}
            with dispatch(stage, env):
                initial = script.respond(request)
                self.assertEqual(initial["cursor"]["nextBatch"], service.HITS[:1])
                more = {"getMore": initial["cursor"]["id"], "collection": coll, "$db": "contract"}
                self.assertEqual(script.respond(more)["cursor"]["nextBatch"], service.HITS[1:])
            with self.assertRaisesRegex(Violation, "missing 1"):
                with dispatch(stage, env):
                    script.respond(request)
            with self.assertRaises(Violation):
                with dispatch(stage, env):
                    script.respond({**request, "collectionUUID": Binary(bytes(16), 4)})
            for local in (bad, read):
                with script.constraint(local, env), self.assertRaises(Violation):
                    script.respond(request)
            stats = operator_usage.audit(entries([raw, client], (plan.name, 2)))["constraints"]
            self.assertEqual(stats["withoutPass"], ["pipeline $search"])

    def test_search_caller_requires_a_registered_script_and_checked_output(self):
        for label in ("search_facet", "searchMeta_facet", "vectorSearch_lookup", "listSearchIndexes_selectors"):
            raw, client = self.pair("pipeline_" + label)
            modified = replace(client.steps[2], peer=())
            bad = replace(client, steps=(*client.steps[:2], modified, *client.steps[3:]))
            self.assertRaises(ValueError, driver.live_search_constraint, None, 22051, bad, {})
            self.assertRaises(ValueError, operator_usage.audit, entries([raw, bad]))
            batch = client.steps[2].expect.fields["reply"].fields["cursor"].fields["firstBatch"]
            self.assertTrue(batch)
            self.assertRaises(Violation, check, batch, [], {})

    def test_primary_preferred_is_emitted_only_for_a_direct_member(self):
        for case in ("listSessions_user", "currentOp_position", "shardedDataDistribution_database"):
            raw, client = self.pair("pipeline_" + case)
            for step, call in zip(raw.steps, client.steps):
                command = call.request["command"]
                self.assertNotIn("$readPreference", step.request)
                self.assertNotIn("$readPreference", command)
                pattern = call.expect.fields["events"][0]["command"]
                preferred = {**command, "$readPreference": {"mode": "primaryPreferred"}}
                if client.profile == "replica":
                    check(pattern, preferred, {})
                    self.assertRaises(Violation, check, pattern, command, {})
                else:
                    check(pattern, command, {})
                    self.assertRaises(Violation, check, pattern, preferred, {})
                for invalid in ("primary", "secondaryPreferred", "nearest"):
                    bad = {**command, "$readPreference": {"mode": invalid}}
                    self.assertRaises(Violation, check, pattern, bad, {})

    def test_no_credit_for_changing_operator_deployment(self):
        for case, expected in (("listSessions_user", "replica"), ("shardedDataDistribution_database", "router")):
            for plan, layer in zip(self.pair("pipeline_" + case), ("wire", "client")):
                self.assertEqual(plan.profile, expected)
                wrong = replace(plan, profile="standalone")
                with self.assertRaisesRegex(ValueError, "invalid operator constraint history"):
                    contract.validate([wrong], contract.rulebook(), layer)

    def test_writing_stage_must_preserve_destination(self):
        for op in ("out", "merge"):
            raw, peer = self.pair(f"pipeline_{op}_terminal")
            self.assertNotEqual(raw.steps[0].request["$db"], peer.steps[0].request["database"])
            valid, bad = [s.request["pipeline"] for s in raw.steps[1:3]]
            self.assertEqual(list(valid[-1]), ["$" + op])
            self.assertEqual(bad[-2], valid[-1])
            self.assertEqual(raw.steps[-1].request["find"], "destination")
            batch = raw.steps[-1].expect.fields["cursor"].fields["firstBatch"]
            original = raw.steps[0].request["documents"][0]
            check(batch, [{**original, "copy": 1}], {})
            self.assertRaises(Violation, check, batch, [{**original, "copy": 2}], {})
            self.assertRaises(Violation, check, batch, [], {})

    def test_bucket_edges_and_bucket_count_are_different_rules(self):
        raw, _ = self.pair("pipeline_bucketAuto_count_large")
        limit = raw.steps[-2].request["pipeline"][0]["$bucketAuto"]["buckets"]
        self.assertIs(type(limit), Long)
        self.assertEqual(limit, 2**31)
        cases = {"bucket_bounds_scalar": 40200, "bucket_bounds_short": 40192,
                 "bucket_bounds_field": 40191, "bucket_bounds_mixed": 40193,
                 "bucket_bounds_repeat": 40194, "bucketAuto_count_zero": 40243,
                 "bucketAuto_count_large": 40242, "bucketAuto_count_text": 40241}
        for suffix, expected in cases.items():
            raw, _ = self.pair("pipeline_" + suffix)
            for code in cases.values():
                reply = {"ok": 0, "code": code, "errmsg": "rejected"}
                if code == expected:
                    check(raw.steps[-2].expect, reply, {})
                else:
                    self.assertRaises(Violation, check, raw.steps[-2].expect, reply, {})

    def test_index_is_an_independent_prerequisite_on_both_paths(self):
        for label in ("query_text_nor", "query_minDistance_near", "query_nearSphere_point"):
            pair = self.pair(label)
            raw, peer = pair
            self.assertNotEqual(raw.steps[0].request["$db"], peer.steps[0].request["database"])
            self.assertEqual(raw.steps[1].command, "createIndexes")
            self.assertEqual(raw.steps[1].request["indexes"], peer.steps[1].request["command"]["indexes"])
            for plan in pair:
                self.assertFalse(run.independent_tail(plan, 3))
                self.assertTrue(run.independent_tail(plan, 4))
                report = operator_usage.audit(entries(pair, (plan.name, 2)))["constraints"]
                self.assertEqual(report["roles"]["query"]["passedBoth"], 0)
                self.assertEqual(report["withoutPass"], ["query " + plan.steps[3].subject.operator])
            incomplete = [event for event in entries(pair) if event[2]["step"] != 2]
            self.assertRaises(ValueError, operator_usage.audit, incomplete)

    def test_positional_projection_and_update_use_distinct_rejections(self):
        projection, _ = self.pair("projection_positional_exclude")
        update, _ = self.pair("update_positional_unmatched")
        self.assertEqual(projection.steps[-2].subject.operator, update.steps[-2].subject.operator)
        self.assertEqual(projection.steps[-2].expect.fields["code"], 31395)
        self.assertEqual(update.steps[-2].expect.fields["writeErrors"][0].fields["code"], 2)

    def test_item_rejection_and_successful_command_are_both_required(self):
        raw, peer = self.pair("update_each_addToSet")
        step = peer.steps[2]
        event = {"name": "update", "database": "contract", "command": step.request["command"]}
        error = {"index": 0, "code": 14, "errmsg": "array required"}
        reply = {"ok": 1.0, "n": 0, "nModified": 0, "writeErrors": [error]}
        good = {"events": [event], "success": True, "reply": reply}
        check(raw.steps[2].expect, reply, {})
        check(step.expect, good, {})
        for patch in ({"ok": 0}, {"code": 14}, {"writeConcernError": {}}, {"n": 1}, {"nModified": 1},
                      {"upserted": []}, {"writeErrors": []}, {"writeErrors": [error, error]},
                      *({"writeErrors": [{**error, k: v}]} for k, v in
                        (("code", 2), ("index", 1), ("index", False), ("errmsg", "")))):
            incoming = {**reply, **patch}
            self.assertRaises(Violation, check, raw.steps[2].expect, incoming, {})
            self.assertRaises(Violation, check, step.expect, {**good, "reply": incoming}, {})
        for patch in ({"success": False}, {"error": error}, {"events": []}):
            self.assertRaises(Violation, check, step.expect, {**good, **patch}, {})

    def test_pop_preserves_input_type_and_state_after_control(self):
        raw, _ = self.pair("update_pop_boolean")
        allowed, rejected = [s.request["updates"][0]["u"]["$pop"]["items"] for s in raw.steps[1:3]]
        self.assertIs(type(allowed), int)
        self.assertIs(rejected, True)
        original = raw.steps[0].request["documents"][0]
        batch = raw.steps[-1].expect.fields["cursor"].fields["firstBatch"]
        check(batch, [{**original, "items": [2, 3]}], {})
        self.assertRaises(Violation, check, batch, [original], {})
        self.assertRaises(Violation, check, batch, [{**original, "items": [2]}], {})

    def test_independent_read_does_not_mask_a_disputed_timezone(self):
        utc = self.pair("expression_dateFromString_zone")
        named = self.pair("expression_dateFromString_named")
        for plan in (*utc, *named):
            self.assertTrue(run.independent_tail(plan, 3))
            self.assertFalse(run.independent_tail(plan, 2))
            request = {**plan.steps[-1].request, "added": True}
            changed = replace(plan, steps=(*plan.steps[:3], replace(plan.steps[-1], request=request)))
            self.assertFalse(run.independent_tail(changed, 3))
            wrong = replace(plan, steps=(*plan.steps[:2], replace(plan.steps[2], request={}), plan.steps[-1]))
            self.assertFalse(run.independent_tail(wrong, 3))
        self.assertEqual(named[0].steps[2].expect.fields["code"], 241)
        missed = utc[0].name, 3
        incomplete = operator_usage.audit(entries(utc, missed))["constraints"]
        self.assertEqual(incomplete["withoutPass"], ["expression $dateFromString"])
        mixed = operator_usage.audit(entries([*utc, *named], missed))["constraints"]
        self.assertFalse(mixed["withoutPass"])
        self.assertEqual(mixed["roles"]["expression"]["complete"], 0)
        self.assertEqual(mixed["roles"]["expression"]["passedBoth"], 1)

    def test_calculated_rejection_requires_the_right_cause_and_a_passing_control(self):
        target = trials.Subject("expression", "$divide", "counterexample")
        valid, zero, text = ([{"$project": {"result": {"$divide": [2, v]}}}] for v in (1, 0, "x"))
        for before, after, rule in ((valid, zero, "arithmetic.operand"), (valid, text, "arithmetic.zero"),
                                    (valid, valid, "expr.divide"), (text, zero, "arithmetic.zero")):
            with self.assertRaises(Unsupported):
                trials.calculated(target, [{"_id": 1}], before, after, rule, driver=False)

    def test_both_divide_error_codes_require_the_matching_driver_value(self):
        raw, driver = self.pair("expression_divide_integer")
        self.assertIn("arithmetic.zero", raw.steps[2].rules)
        step = driver.steps[2]
        event = {"name": "aggregate", "database": "contract", "command": step.request["command"]}
        for code, other in ((2, 16608), (16608, 2)):
            reply = {"ok": 0, "code": code, "errmsg": "division by zero"}
            error = {"domain": "server", "code": code, "message": "division by zero"}
            value = {"events": [event], "success": False, "reply": reply, "error": error}
            check(step.expect, value, {})
            self.assertRaises(Violation, check, step.expect, {**value, "error": {**error, "code": other}}, {})

    def test_index_metadata_is_absent_on_scan(self):
        plan, _ = self.pair("expression_meta_text")
        step = plan.steps[1]
        name = "contract." + step.request["aggregate"]
        cursor = {"ns": name, "id": Long(0), "firstBatch": [{"a": 2}]}
        check(step.expect, {"ok": 1, "cursor": cursor}, {})
        for value in (None, {}, {"_id": 1}):
            bad = {**cursor, "firstBatch": [{"a": 2, "result": value}]}
            self.assertRaises(Violation, check, step.expect, {"ok": 1, "cursor": bad}, {})

    def test_array_key_is_one_expression_and_retains_bson_width(self):
        raw, _ = self.pair("expression_toHashedIndexKey_sibling")
        step = raw.steps[1]
        namespace = "contract." + step.request["aggregate"]
        expected = {"_id": 1, "empty": Long(8849948234993459283), "words": Long(-2938911267422831539),
                    "computed": Long(-2938911267422831539), "literal": Long(12), "pair": Long(12)}
        for patch in ({}, {"literal": Long(13)}, {"pair": 12}, {"computed": Long(0)}, {"empty": Long(1)}):
            cursor = {"id": Long(0), "ns": namespace, "firstBatch": [{**expected, **patch}]}
            value = {"ok": 1.0, "cursor": cursor}
            if patch:
                self.assertRaises(Violation, check, step.expect, value, {})
            else:
                check(step.expect, value, {})

    def test_expression_value_and_arity_are_separate_constraints(self):
        def value(name):
            plan, _ = self.pair("expression_anyElementTrue_" + name)
            return [s.request["pipeline"][-1]["$project"]["result"]["$anyElementTrue"]
                    for s in plan.steps[1:3]]

        self.assertEqual(value("short"), [["$x"], []])
        self.assertEqual(value("long"), [["$x"], ["$x", "$x"]])
        self.assertEqual(value("scalar"), [["$x"], ["$a"]])
        plan, _ = self.pair("expression_sum_sibling")
        before, after = (s.request["pipeline"][-1]["$project"]["result"] for s in plan.steps[1:3])
        self.assertEqual(after, {**before, "extra": 1})

    def test_expression_rejection_requires_the_correct_operator_and_condition(self):
        for case, codes in (("log_zero", (28758,)), ("log_base_zero", (28759,)),
                            ("setUnion_right", (17043, 5126900, 7158100)),
                            ("setEquals_left", (17044, 5126900, 7158100))):
            plan, _ = self.pair("expression_" + case)
            expected = plan.steps[2].expect
            for code in (28758, 28759, 17043, 17044, 5126900, 7158100, 999):
                value = {"ok": 0, "code": code, "errmsg": "invalid input"}
                if code in codes:
                    check(expected, value, {})
                else:
                    self.assertRaises(Violation, check, expected, value, {})

    def test_group_arity_and_count_failures_are_separate(self):
        array, _ = self.pair("group_push_array_value")
        expected = array.steps[1].request["pipeline"][1]["$group"]["result"]
        rejected = array.steps[2].request["pipeline"][1]["$group"]["result"]
        self.assertEqual(expected["$push"]["$literal"], rejected["$push"])
        self.assertEqual(rejected["$push"], [4, 5, 6])
        for name in ("minN", "maxN", "firstN", "lastN", "bottomN", "topN"):
            for label, code in (("string", 5787902), ("fraction", 5787903), ("zero", 5787908), ("negative", 5787908)):
                program, _ = self.pair(f"group_{name}_{label}")
                reply = {"ok": 0.0, "code": code, "errmsg": "count rejected"}
                check(program.steps[2].expect, reply, {})
                check(program.steps[2].expect, {**reply, "code": 7548606}, {})
                for wrong in {5787902, 5787903, 5787908, 5787906, 8155708} - {code}:
                    self.assertRaises(Violation, check, program.steps[2].expect, {**reply, "code": wrong}, {})

    def test_unspecified_error_still_requires_the_same_code(self):
        _, program = self.pair("group_count_fields")
        step = program.steps[2]
        event = {"name": "aggregate", "database": "contract", "command": step.request["command"]}
        reply = {"ok": 0, "code": 55, "errmsg": "rejected"}
        error = {"domain": "server", "code": 55, "message": "rejected"}
        result = {"events": [event], "success": False, "error": error, "reply": reply}
        check(step.expect, result, {})
        for incoming, returned in ((1, 2), (0, 0), (-1, -1), (True, True), (55, 55.0)):
            bad = {**result, "reply": {**reply, "code": incoming}, "error": {**error, "code": returned}}
            self.assertRaises(Violation, check, step.expect, bad, {})

    def test_driver_needs_both_reply_and_matching_server_error(self):
        _, peer = self.pair("window_firstN_fraction")
        step = peer.steps[2]
        event = {"name": "aggregate", "database": "contract", "command": step.request["command"]}
        for code in (5787903, 8070607, 8178107):
            reply = {"ok": 0.0, "code": code, "errmsg": "invalid n"}
            error = {"domain": "server", "code": code, "message": "invalid n"}
            good = {"events": [event], "success": False, "reply": reply, "error": error}
            check(step.expect, good, {})
            for fields in ({"events": []}, {"success": True}, {"reply": {**reply, "cursor": {}}},
                           {"reply": {**reply, "ok": 1}}, {"error": {**error, "domain": "other"}},
                           {"error": {**error, "code": 5787903 if code != 5787903 else 8178107}},
                           {"reply": {**reply, "code": 8155711}, "error": {**error, "code": 8155711}}):
                env = {}
                with self.assertRaises(Violation):
                    check(step.expect, {**good, **fields}, env)
                self.assertEqual(env, {})

    def test_rank_failure_precedence_and_types(self):
        raw, _ = self.pair("window_documentNumber_precedence")
        step = raw.steps[2]
        spec = step.request["pipeline"][0]["$setWindowFields"]
        self.assertNotIn("sortBy", spec)
        self.assertIn("window", spec["output"]["result"])
        good = {"ok": 0, "code": 5371601, "errmsg": "explicit frame"}
        check(step.expect, good, {})
        for bad in ({"code": 5371602}, {"code": Long(5371601)}, {"errmsg": ""}, {"writeErrors": []},
                    {"cursor": {}}, {"ok": 1}):
            self.assertRaises(Violation, check, step.expect, {**good, **bad}, {})

    def test_no_credit_for_partial_or_mislabeled_history(self):
        plans = self.pair("window_avg_documents_unsorted")
        raw, client = plans
        for plan in plans:
            for pos in range(1, 5):
                report = operator_usage.audit(entries(plans, (plan.name, pos)))["constraints"]
                self.assertEqual(report["incomplete"], [{"history": raw.name, "raw": plan != raw,
                                                         "driver": plan != client}])
                self.assertEqual(report["roles"]["window"]["complete"], 0)
        self.assertRaises(ValueError, operator_usage.audit, entries([client]))
        self.assertRaises(ValueError, operator_usage.audit, list(entries(plans))[:-1])
        changed = replace(raw, steps=(raw.steps[0], raw.steps[-1], *raw.steps[2:]))
        self.assertRaises(ValueError, operator_usage.audit, entries([changed, client]))
        with self.assertRaisesRegex(ValueError, "invalid operator constraint history"):
            contract.validate([changed], contract.rulebook())
        updated = replace(client.steps[2], subject=replace(client.steps[2].subject, operator="$max"))
        with self.assertRaisesRegex(ValueError, "invalid operator constraint history"):
            contract.validate([replace(client, steps=(*client.steps[:2], updated, client.steps[3]))],
                              contract.rulebook(), layer="client")
