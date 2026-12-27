import unittest

import contract
import bsoncodec
from mongo80 import expressions, predicate, scripting as js, scripting_cases as cases
from mongo80.terms import Code, Long, Unsupported, Violation, check


class ScriptingTests(unittest.TestCase):
    def test_code_bytes_and_scope_length(self):
        for value, tag in (("a", 2), (Code("a"), 13), (Code("a", {}), 15)):
            self.assertEqual(bsoncodec.element(value)[0], tag)
        self.assertEqual(bsoncodec.element(Code("é"))[1], b"\x03\0\0\0\xc3\xa9\0")
        self.assertEqual(bsoncodec.element(Code("a", {}))[1], b"\x0f\0\0\0\x02\0\0\0a\0\x05\0\0\0\0")
        doc = {"v": Code("x", {"a": Long(1)})}
        data = bsoncodec.encode(doc)
        check(doc, bsoncodec.decode(data), {})
        for delta in (-1, 1):
            with self.assertRaises(Violation):
                bsoncodec.decode(data[:7] + bytes([data[7] + delta]) + data[8:])
        for bad in (None, "x", Code("x"), Code("x", {"a": 1}), Code("y", {"a": Long(1)})):
            with self.assertRaises(Violation):
                check(doc, {"v": bad}, {})
        for bad in ("a\0b", 5, False):
            with self.assertRaises(Unsupported):
                Code(bad)

    def test_where_checks_scope_and_rows(self):
        for body in (js.EXPRESSION, Code(js.PREDICATE), js.ALIAS):
            match = predicate.predicate({"$where": body, "team": "a"}, set())
            self.assertEqual([r["_id"] for r in cases.rows() if match(r)], [3])
        for body in ("unknown", 2, Code(js.PREDICATE, {})):
            with self.assertRaises(Unsupported):
                predicate.predicate({"$where": body}, set())
        with self.assertRaises(Unsupported):
            predicate.predicate({"list": {"$elemMatch": {"v": 1, "$where": js.PREDICATE}}}, set())

    def test_sleep_predicates_do_not_invoke_a_clock_in_the_model(self):
        for body in ("sleep(0) || true", js.MEASURE, js.PAUSE):
            rules = set()
            self.assertTrue(js.where(body, rules)({}))
            self.assertEqual(rules, {"script.sleep"})
        for unknown in ("sleep(1)", "sleep(2000) || false", Code(js.PAUSE, {})):
            with self.assertRaises(Unsupported):
                js.where(unknown, set())

    def test_sleep_deadline_and_readback(self):
        plans = list(cases.sleeping())
        self.assertEqual(len(plans), 6)
        for plan in plans:
            _, step, read = plan.steps
            limited = "maxTimeMS" in step.request
            if limited:
                self.assertEqual(step.request["maxTimeMS"], 40)
                check(step.expect, {"ok": 0, "code": 50, "errmsg": "deadline"}, {})
                for bad in ({"ok": 1}, {"ok": 0, "code": 139, "errmsg": "script"}):
                    with self.assertRaises(Violation):
                        check(step.expect, bad, {})
            else:
                self.assertIn("script.sleep", step.rules)
            expected = {"_id": 1}
            if step.command == "update" and not limited:
                expected["a"] = "bar"
            self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], [expected])

    def test_projection_is_closed_and_does_not_evaluate_source(self):
        value = expressions.value(cases.expr(), {"v": -2}, set())
        check(value, -6.0, {})
        check(value, -6, {})
        for wrong in (-2, True, 6, "-6"):
            with self.assertRaises(Violation):
                check(value, wrong, {})
        for expr in (cases.expr(body="unknown"), cases.expr(lang="JS"), cases.expr(args={}),
                     cases.expr(args=()), cases.expr(args=(True, 2)), cases.expr(body=Code(js.SCALE, {}))):
            with self.assertRaises(Unsupported):
                expressions.value(expr, {"v": 3}, set())

    def test_rejections_preserve_input_and_declaration(self):
        for plan in cases.histories():
            for i, step in enumerate(plan.steps):
                if any(key in step.rules for key in ("script.where_type", "script.nested",
                                                     "script.function_shape", "script.validator")):
                    with self.assertRaises(Violation):
                        check(step.expect, {"ok": 1}, {})
                    self.assertEqual(plan.steps[i+1].command, "create" if step.command == "create" else "find")

    def test_cursor_monitor_observes_code_and_followup_batches(self):
        plans = {p.name: p for p in contract.compile_plans("scripting")}
        call = plans["driver-script_predicate"].steps[-1]
        event, more = call.expect.fields["events"]
        check(event["command"].fields["filter"], {"$where": Code(js.PREDICATE)}, {})
        self.assertEqual(more["name"], "getMore")
        output = plans["driver-script_projection"].steps[-1].expect.fields
        self.assertEqual([e["name"] for e in output["events"]], ["aggregate", "getMore", "getMore"])
        check(output["rows"][0], {"_id": 1, "triple": -6, "negative": 4, "constant": 7}, {})


class AccumulatorTests(unittest.TestCase):
    def test_published_examples_are_distinct_textual_measurements(self):
        import sources
        values = sources.rows("script_averages")
        self.assertEqual({row["rating"] for row in values}, {"G", "PG", "PG-13", "R"})
        self.assertEqual(values[0]["script"], "6.628092243186578")
        self.assertEqual(values[0]["builtin"], "6.6280922431865825")

    def test_exact_state_and_order_independence(self):
        from mongo80 import aggregation
        rows = cases.ratings()
        for data in (rows, rows[::-1], rows[::2] + rows[1::2]):
            result = aggregation.pipeline(data, cases.group(), set())
            expected = [{"_id": 1, "state": {"n": 2, "total": 5}, "mean": 2.5},
                        {"_id": 2, "state": {"n": 2.0, "total": 14}, "mean": 7.0}]
            check(result, expected, {})
            for bad in ({"n": 1, "total": 5}, {"n": 2, "total": True}, {"total": 5}):
                with self.assertRaises(Violation):
                    check(result, [{**expected[0], "state": bad}, expected[1]], {})
            weights = aggregation.pipeline(data, cases.group(dynamic=True), set())
            check(weights, [{"_id": 1, "value": 5}, {"_id": 2, "value": 14}], {})

    def test_automatic_buckets_allow_only_constant_init_values(self):
        from mongo80 import aggregation
        rows = cases.ratings()
        expected = aggregation.pipeline(rows, cases.bucket(automatic=True), set())
        check(expected, [{"_id": {"min": 1, "max": 2}, "weighted": 10, "mean": 2.5},
                         {"_id": {"min": 2, "max": 2}, "weighted": 28, "mean": 7}], {})
        with self.assertRaises(Unsupported):
            aggregation.pipeline(rows, cases.bucket(automatic=True, key="$g"), set())

    def test_arbitrary_code_cannot_enter_arithmetic_model(self):
        from mongo80 import aggregation
        for key in ("accumulate", "init", "merge", "finalize"):
            stages = cases.group()
            stages[0]["$group"]["mean"]["$accumulator"][key] = Code("unknown")
            with self.assertRaises(Unsupported):
                aggregation.pipeline(cases.ratings(), stages, set())

    def test_named_key_and_scalar_review_stay_separate(self):
        from mongo80 import aggregation
        rules = set()
        result = aggregation.pipeline(cases.ratings(), cases.named_group(), rules)
        self.assertIn("script.group_init", rules)
        self.assertNotIn("script.scalar_weight", rules)
        check(result, [{"_id": {"g": 2}, "value": 14}, {"_id": {"g": 1}, "value": 10}], {})
        with self.assertRaises(Violation):
            check(result, [{"_id": {"g": 2}, "value": 14}, {"_id": {"g": 1}, "value": 5}], {})
        _, first, second = cases.scalar_group().steps
        self.assertEqual(first.review.rule, "script.scalar_init")
        def reply(first_value):
            rows = [{"_id": 1, "value": first_value}, {"_id": 2, "value": 14}]
            return {"ok": 1, "cursor": {"id": Long(0), "ns": "contract.script_dynamic", "firstBatch": rows}}

        for step in (first, second):
            check(step.expect, reply(5), {})
            check(step.review.expect, reply(10), {})
            with self.assertRaises(Violation):
                check(step.expect, reply(10), {})
        with self.assertRaises(Violation):
            check(first.expect, reply(9), {})
        with self.assertRaises(Violation):
            check(first.review.expect, reply(5), {})

    def test_init_argument_resolves_name_on_the_key(self):
        from mongo80 import aggregation

        for field, total in (("$alias", 10), ("$g", 5)):
            result = aggregation.pipeline(cases.ratings(), cases.named_group("alias", field), set())
            rows = [{"_id": {"alias": 1}, "value": total}, {"_id": {"alias": 2}, "value": 14}]
            check(result, rows, {})
            rows[0]["value"] = 15 - total
            with self.assertRaises(Violation):
                check(result, rows, {})


class DisabledTests(unittest.TestCase):
    def test_disabled_deployment_is_required_and_commands_stay_live(self):
        from dataclasses import replace
        import run
        plans = contract.compile_plans("no-scripting")
        profile, = {profile for profile, _ in run.deployments(plans)}
        self.assertEqual(profile, "no-scripting")
        first, *others = plans
        with self.assertRaisesRegex(ValueError, "requires --noscripting"):
            contract.validate([replace(first, profile="standalone")], contract.rulebook())
        denied = [s for p in plans for s in p.steps if "script.disabled" in s.rules]
        self.assertCountEqual([s.command for s in denied], ["find", "aggregate", "aggregate",
                                                            "mapReduce", "mapReduce"])
        for step in denied:
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1}, {})
        publication = next(p for p in plans if p.name == "output_map_off")
        destination, source = publication.steps[-2:]
        self.assertEqual(destination.expect.fields["cursor"].fields["firstBatch"], [{"_id": 8, "value": 10}])
        self.assertEqual(source.request["find"], "source")
        stored = next(p for p in plans if p.name == "script_off_types")
        self.assertEqual(stored.steps[-1].expect.fields["cursor"].fields["firstBatch"], cases.scripts())

    def test_client_reports_errors_then_can_read(self):
        plan, = cases.disabled_clients()
        self.assertEqual(plan.profile, cases.DISABLED)
        for call in plan.steps[1:-1]:
            result = call.expect.fields
            self.assertIs(result["success"], False)
            self.assertEqual(result["error"].fields["domain"], "server")
            self.assertEqual(result["events"][0]["name"], call.command)
        self.assertEqual(plan.steps[-1].expect.fields["rows"], cases.ratings())
