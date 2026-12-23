from collections import Counter
from dataclasses import replace
import unittest

import contract
import sources
import write_concern_tables as tables
from mongo80 import concern_options as wc
from mongo80.terms import Long, Violation, check, fail, ok


class WriteConcernSources(unittest.TestCase):
    def test_all_pages_have_both_decisions_without_credit_for_a_skip(self):
        rows = sources.rows("commands")
        decisions = {}
        for row in rows:
            if row["removed"]:
                self.assertNotIn("writeConcern", row)
                continue
            current = row["writeConcern"]
            self.assertEqual(current["source"], tables.SOURCE)
            self.assertLess(current["ordinary"]["line"], current["timeSeries"]["line"])
            decisions[row["command"]] = current
        ordinary = Counter(v["ordinary"]["decision"] for v in decisions.values())
        self.assertEqual(ordinary, Counter(test=43, unsupported=107, unrelated=4, internal=2,
                                           deprecated=1, directShardOnly=1))
        self.assertEqual(decisions["updateUser"]["ordinary"]["decision"], "test")
        self.assertEqual(decisions["updateUser"]["timeSeries"]["decision"], "otherCommand")
        self.assertEqual(decisions["updateUser"]["timeSeries"]["target"], "updateRole")
        self.assertEqual(decisions["updateRole"]["timeSeries"]["decision"], "reuse")
        empty = tables.inspect(decisions["count"], [], Counter())
        self.assertEqual(empty["observations"], {})
        self.assertEqual(empty["examples"], {})

    def test_nested_and_borrowed_rows_cannot_replace_ordinary_entries(self):
        body = '    ping: {skip: "does not accept write concern"},'
        def table(s):
            return tables.table("const a = {\n" + s + "\n};", "a", {"ping"})

        self.assertEqual(table(body)["ping"]["decision"], "unsupported")
        for bad in ("    " + body, '    ping: wcCommandsTests["ping"],', body + "\n" + body,
                    body.replace("does not accept", "supports")):
            with self.assertRaises(ValueError):
                table(bad)

    def test_rejection_and_acknowledgment_credit_requires_the_expected_envelope(self):
        req = {"ping": 1, "$db": "db"}
        denied = wc.unsupported(req, {"w": 1}, "wc.router")
        item = {"ordinary": {"decision": "unsupported"}, "timeSeries": {"decision": "unsupported"}}
        for step, score in ((denied, 1), (replace(denied, request=req), 0), (replace(denied, expect=fail(72)), 0),
                            (replace(denied, expect=fail(2)), 0), (replace(denied, expect=ok()), 0)):
            totals = Counter()
            tables.inspect(item, [(step, {"history": "wc", "step": 1})], totals)
            self.assertEqual(totals["unsupportedChecked"], score)


class WriteConcernOptions(unittest.TestCase):
    def test_rejected_command_never_accepts_concern_or_item_errors(self):
        for name in ("count", "find", "distinct", "mapReduce"):
            _, a, b, control, read = wc.read_only(name).steps
            for step, value in ((a, "invalid"), (b, 1)):
                self.assertEqual(step.request, wc.add(control.request, {"w": value}))
                expected = {"ok": 0, "code": 72, "errmsg": "unsupported"}
                check(step.expect, expected, {})
                for mutation in ({"code": 2}, {"ok": 1}, {"writeConcernError": {}}, {"writeErrors": []}):
                    with self.assertRaises(Violation):
                        check(step.expect, {**expected, **mutation}, {})
            self.assertEqual(read.command, "find")
            with self.assertRaises(ValueError):
                wc.add(a.request, {})

    def test_preflight_preserves_state_across_all_three_rejections(self):
        for action in wc.ACTIONS:
            plan = wc.standalone(action)
            failed = [i for i, s in enumerate(plan.steps) if "wc.preflight" in s.rules]
            accepted, = [i for i, s in enumerate(plan.steps) if "wc.journal" in s.rules]
            positive = plan.steps[accepted]
            self.assertEqual(positive.request["writeConcern"], {"w": 1, "j": True})
            self.assertIn("writeConcernError", positive.expect.absent)
            self.assertEqual(len(failed), 3)
            self.assertGreater(len(plan.steps), accepted + 1)
            before = plan.steps[1:failed[0]]
            self.assertTrue(before)
            for pos, end, wc_doc in zip(failed, failed[1:] + [accepted], wc.INVALID, strict=True):
                step = plan.steps[pos]
                self.assertEqual(step.request, {**positive.request, "writeConcern": wc_doc})
                self.assertEqual(plan.steps[pos + 1:end], before)
                error = {"ok": 0, "code": 2, "errmsg": "invalid concern"}
                check(step.expect, error, {})
                for mutation in ({"ok": 1}, {"code": True}, {"writeConcernError": {}}, {"writeErrors": []}):
                    with self.assertRaises(Violation):
                        check(step.expect, {**error, **mutation}, {})
        plan = wc.standalone("insert")
        reply = {"ok": 1, "cursor": {"ns": "catalog_wc_write_insert.items", "id": Long(0),
                                     "firstBatch": [{"_id": 1, "type": "oak"}]}}
        check(plan.steps[3].expect, reply, {})
        with self.assertRaises(Violation):
            check(plan.steps[-1].expect, reply, {})

    def test_router_distinguishes_an_empty_concern_from_omission(self):
        blocked, empty, control, *rest = wc.router().steps
        self.assertEqual(empty.request, wc.add(control.request, {}))
        self.assertEqual(blocked.request, wc.add(control.request, {"w": 1}))
        self.assertEqual([s.command for s in rest], ["insert", "insert", "find", "delete", "delete", "find"])
        self.assertEqual(rest[2].expect.fields["cursor"].fields["firstBatch"], [{"_id": 1}, {"_id": 2}])
        self.assertEqual(rest[5].expect.fields["cursor"].fields["firstBatch"], [])

    def test_apply_ops_does_not_allow_an_unrelated_write(self):
        plan = wc.standalone("applyOps")
        changed = replace(plan.steps[-2], request={"applyOps": [], "$db": "admin"})
        with self.assertRaisesRegex(ValueError, "restricted administration"):
            contract.validate([replace(plan, steps=(*plan.steps[:-2], changed, plan.steps[-1]))], contract.rulebook())

    def test_majority_effects_and_strict_migration_toggle(self):
        from mongo80 import live_quorum, refinement

        plans = [wc.primary(), wc.primary(pair=True), wc.note(), wc.migrations(), *live_quorum.histories()]
        affected = [s for p in plans for s in p.steps if "wc.majority" in s.rules]
        self.assertEqual(set(s.command for s in affected), set(contract.rulebook()["wc.majority"]["commands"]))
        for step in affected:
            self.assertEqual(step.request["writeConcern"], {"w": "majority", "wtimeout": 8000})
            self.assertIn("writeConcernError", step.expect.absent)
        reads = [s for s in wc.migrations().steps if "wc.catalog" in s.rules]
        self.assertEqual(len(reads), 5)
        self.assertEqual(reads[0], reads[1])
        self.assertEqual(reads[0], reads[3])
        base = {"_id": reads[0].request["filter"]["_id"], "key": {"code": 1}}

        def reply(row):
            return {"ok": 1, "cursor": {"id": Long(0), "ns": "config.collections", "firstBatch": [row]}}

        check(reads[0].expect, reply(base), {})
        check(reads[2].expect, reply({**base, "permitMigrations": False}), {})
        check(reads[4].expect, reply({**base, "key": refinement.EXTENDED}), {})
        for step, wrong in ((reads[0], {**base, "permitMigrations": True}), (reads[2], base),
                            (reads[4], {**base, "key": {"v": 1, "code": 1}})):
            with self.assertRaises(Violation):
                check(step.expect, reply(wrong), {})
        denied, = [s for s in wc.migrations().steps if "wc.migration_type" in s.rules]
        self.assertEqual((denied.invalid_type, denied.request["allowMigrations"]), ("allowMigrations", "false"))
        with self.assertRaises(Violation):
            check(denied.expect, {"ok": 0, "code": 72, "errmsg": "other option"}, {})

    def test_same_destination_requires_the_movement_precondition(self):
        single, pair = wc.primary(), wc.primary(pair=True)
        for plan, flag in ((single, False), (pair, True)):
            info = [s for s in plan.steps if s.command == "getClusterParameter"]
            self.assertEqual(len(info), 1 + int(flag))
            for step in info:
                actual = {"_id": wc.CARDINALITY, "hasTwoOrMoreShards": flag}
                check(step.expect, {"ok": 1, "clusterParameters": [actual]}, {})
                with self.assertRaises(Violation):
                    check(step.expect, {"ok": 1, "clusterParameters": [{**actual, "hasTwoOrMoreShards": not flag}]}, {})
        negative = [s for s in single.steps if s.command == "movePrimary"]
        positive = [s for s in pair.steps if s.command == "movePrimary"]
        self.assertEqual([s.request for s in negative], [s.request for s in positive[:2]])
        self.assertEqual(len(positive), 4)
        self.assertNotEqual(positive[0].request["to"], positive[-1].request["to"])
        for bad, good in zip(negative, positive[:2], strict=True):
            failure = {"ok": 0, "code": 20, "errmsg": "disabled"}
            check(bad.expect, failure, {})
            check(good.expect, {"ok": 1}, {})
            with self.assertRaises(Violation):
                check(bad.expect, {"ok": 1}, {})
            with self.assertRaises(Violation):
                check(good.expect, failure, {})
        with self.assertRaisesRegex(ValueError, "invalid single-shard cardinality"):
            contract.validate([replace(single, steps=single.steps[1:])], contract.rulebook())


class UnsupportedWriteConcern(unittest.TestCase):
    def test_each_matched_pair_changes_only_the_explicit_concern(self):
        from mongo80 import concern_rejections as cases
        from mongo80.terms import same_pattern

        actual = Counter()
        source = {r["command"] for r in sources.rows("commands") if not r["removed"]
                  and r["writeConcern"]["ordinary"]["decision"] == "unsupported"}
        self.assertEqual(source, set(contract.rulebook()[cases.RULE]["commands"]))
        for plan in cases.histories():
            for index, step in enumerate(plan.steps):
                if cases.RULE not in step.rules:
                    continue
                actual[step.command] += 1
                self.assertIn(step.command, source)
                control = plan.steps[index + 1]
                self.assertNotIn("writeConcern", control.request)
                self.assertTrue(same_pattern(step.request, wc.add(control.request, {"w": 1})))
                value = {"ok": 0, "code": 72, "errmsg": "unsupported"}
                check(step.expect, value, {})
                with self.assertRaises(Violation):
                    check(step.expect, {**value, "writeConcernError": {"code": 64}}, {})
        for name in ("getMore", "killCursors", "fsyncUnlock", "dbHash", "rolesInfo", "logout"):
            self.assertGreaterEqual(actual[name], 1)
        self.assertGreaterEqual(len(actual), 35)

    def test_refuse_a_missing_or_repeated_control(self):
        from mongo80 import concern_rejections as cases
        plan = next(cases.inspection())
        with self.assertRaises(ValueError):
            cases.paired(plan, "getMore")
        with self.assertRaises(ValueError):
            cases.paired(plan, "hostInfo", "hostInfo")
        with self.assertRaises(ValueError):
            cases.rejection(plan.steps[0])
        with self.assertRaises(ValueError):
            cases.rejection(replace(plan.steps[1], flags=1))
