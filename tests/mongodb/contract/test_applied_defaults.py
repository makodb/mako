from collections import Counter
from dataclasses import replace
import json
import unittest

import contract
import default_tables
import run
import sources
from mongo80 import applied_defaults as applied, replica, routing, syntax
from mongo80.terms import Long, Violation, check


class DefaultsTableTests(unittest.TestCase):
    def test_collmod_write_concern_has_numeric_and_named_forms(self):
        label = syntax.SUPPLEMENT["collMod"][481]["writeConcern.w"]
        for valid in (1, Long(2), "majority", "twoDC"):
            self.assertTrue(syntax.accepts(label, valid))
        for invalid in ("", None, True, [], {"w": 1}):
            self.assertFalse(syntax.accepts(label, invalid))

    def test_every_page_has_a_source_and_the_postponed_command_has_a_real_test(self):
        rows = {r["command"]: r["concernDefaults"] for r in sources.rows("commands") if not r["removed"]}
        self.assertEqual(len(rows), 158)
        selected = {k: v for k, v in rows.items() if v["decision"] == "test"}
        self.assertEqual(len(selected), 34)
        self.assertEqual(Counter(v["observer"] for v in selected.values()), {"profile": 13, "log": 21})
        self.assertEqual({k for k, v in selected.items() if v["read"]}, applied.READ)
        self.assertEqual({k for k, v in selected.items() if not v["write"]}, applied.READ - {"aggregate"})
        self.assertTrue(selected["setDefaultRWConcern"]["config"])
        self.assertGreater(selected["setDefaultRWConcern"]["line"], selected["setDefaultRWConcern"]["scheduledAfter"])
        self.assertEqual(rows["moveRange"]["decision"], "explicitThrottle")
        self.assertEqual(rows["create"]["decision"], "forwarded")

    def test_an_exemption_or_nested_property_does_not_establish_selection(self):
        text = """let testCases = {
    find: {
        command: {
            checkReadConcern: false,
        },
        checkReadConcern: true,
        checkWriteConcern: false,
    },
};
let setDefaultRWConcernActualTestCase = {
};
"""
        self.assertTrue(default_tables.table(text, {"find"})["find"]["read"])
        for bad in (text.replace("        checkReadConcern: true,\n", ""),
                    text.replace("Concern: true", "Concern: unknown"),
                    text.replace("find: {", 'find: {skip: "unreviewed"},'),
                    text.replace("    find:", "        find:")):
            with self.assertRaises(ValueError):
                default_tables.table(bad, {"find"})


class ObservedDefaultsTests(unittest.TestCase):
    def test_own_deployment_per_scenario(self):
        profiles = [applied.profiled(p, s) for p in ("replica", replica.ROUTER) for s in applied.SCENARIOS]
        plans = [replica.bootstrap(), routing.bootstrap(), *profiles]
        groups = list(run.deployments(plans))
        self.assertEqual(len(groups), 14)
        for profile, group in groups:
            self.assertEqual(len(group), 2)
            self.assertEqual(group[0].name, replica.SETUPS[profile])
            setup = [s for s in group[1].steps if s.command == "profile"]
            self.assertEqual([s.request["profile"] for s in setup], [2, 0])
            self.assertTrue(all(s.on_member == (profile == replica.ROUTER) for s in setup))

    def test_profile_is_bound_to_comment_and_separates_inherited_concerns(self):
        for scenario in applied.SCENARIOS:
            case = applied.profiled(replica.ROUTER, scenario)
            i = next(i for i, s in enumerate(case.steps) if s.command == "aggregate")
            target, read = case.steps[i:i + 2]
            self.assertFalse(target.on_member)
            self.assertTrue(read.on_member)
            tag = target.request["comment"]
            source = "customDefault" if scenario == "inherit" else "clientSupplied"
            self.assertEqual(read.request["filter"], {"command.comment": tag, "errCode": {"$exists": False},
                "readConcern.level": "majority", "readConcern.provenance": source,
                "writeConcern.w": "majority", "writeConcern.wtimeout": 1234567, "writeConcern.provenance": source})
            self.assertEqual(read.request["readConcern"], {"level": "local"})
            seed = next(s for s in case.steps if s.command == "insert")
            barrier = next(s for s in case.steps if s.command == "find")
            self.assertEqual(seed.request["writeConcern"], {"w": "majority"})
            self.assertEqual(barrier.request["readConcern"]["afterClusterTime"].name,
                             seed.expect.fields["operationTime"].name)
            for field in ("readConcern", "writeConcern"):
                self.assertEqual(field in target.request, scenario != "inherit")
                self.assertEqual("provenance" in target.request.get(field, {}),
                                 scenario in ("provided", "labeled", "again"))
            value = {"command": {"comment": tag}, "readConcern": {"level": "majority", "provenance": source},
                     "writeConcern": {"w": "majority", "wtimeout": Long(1234567), "provenance": source}}

            def check_batch(batch):
                result = {"id": Long(0), "ns": read.request["$db"] + ".system.profile", "firstBatch": batch}
                check(read.expect, {"ok": 1, "cursor": result}, {})

            check_batch([value])
            for batch in ([], [value, value], [{**value, "command": {"comment": "other"}}],
                          [{**value, "writeConcern": {**value["writeConcern"], "wtimeout": 7654321}}],
                          [{**value, "readConcern": {**value["readConcern"], "provenance": "implicitDefault"}}]):
                with self.assertRaises(Violation):
                    check_batch(batch)

    def test_a_successful_operation_without_a_matching_observer_gets_no_credit(self):
        plan = applied.profiled("replica", "inherit")
        i = next(i for i, s in enumerate(plan.steps) if s.command == "aggregate")
        pages = {c["command"]: c for c in sources.rows("commands") if c["command"] == "aggregate"}
        result = default_tables.bind(pages, [plan])
        self.assertEqual((result["cases"], result["measured"]), (14, 1))
        for plan2 in (replace(plan, steps=plan.steps[:i + 1]),
                      replace(plan, steps=(*plan.steps[:i + 1], plan.steps[i - 1]))):
            with self.assertRaises(ValueError):
                default_tables.bind(pages, [plan2])
        with self.assertRaises(ValueError):
            default_tables.bind(pages, [plan, plan])


class RecordedDefaults(unittest.TestCase):
    def test_only_one_matching_completed_command_in_the_global_log(self):
        plan = applied.logged_writes("replica", "inherit")
        i = next(i for i, s in enumerate(plan.steps) if s.command == "delete")
        cmd, observer = plan.steps[i:i + 2]
        marker = cmd.request["comment"]
        self.assertNotIn("writeConcern", cmd.request)
        self.assertEqual(observer.command, "getLog")
        payload = {"delete": "items", "comment": marker}
        wc = {"w": "majority", "wtimeout": 1234567, "provenance": "customDefault"}
        attrs = {"command": payload, "writeConcern": wc}

        header = {"t": {"$date": "2024-03-21T00:00:00Z"}, "s": "I", "id": 12345,
                  "c": "COMMAND", "ctx": "conn10", "msg": "command"}

        def verify(*items):
            logs = [json.dumps({**header, "attr": {**a, "test": "private sentinel"}}) for a in items]
            check(observer.expect, {"ok": 1, "log": logs}, {})

        for line in (json.dumps({"attr": attrs}), json.dumps({**header, "attr": attrs})[:-1]):
            with self.assertRaises(Violation):
                check(observer.expect, {"ok": 1, "log": [line]}, {})

        # A request echo lacks a separate effective concern.
        echo = {"command": {**payload, "writeConcern": wc}}
        other = {**attrs, "command": {**payload, "comment": marker + "2"}}
        verify(echo, other, attrs)
        for records in ((echo,), (other,), (attrs, attrs), ({**attrs, "errCode": 72},),
                        ({**attrs, "command": {"update": "items", "comment": marker}},),
                        ({**attrs, "writeConcern": {**wc, "provenance": "clientSupplied"}},),
                        ({**attrs, "writeConcern": {**wc, "wtimeout": "1234567"}},)):
            with self.assertRaises(Violation) as caught:
                verify(*records)
            self.assertNotIn("private sentinel", str(caught.exception))

    def test_write_log_measurements_check_both_command_and_observer(self):
        entries = {r["command"]: r for r in sources.rows("commands") if not r["removed"]}
        totals = default_tables.bind(entries, list(applied.histories()))
        self.assertEqual((totals["cases"], totals["measured"], totals["completeSets"]), (455, 455, 34))
        for cmd, row in entries.items():
            spec = row["concernDefaults"]
            if spec["decision"] != "test":
                self.assertNotIn("checks", spec)
                continue
            checks = spec["checks"]
            self.assertEqual(len(checks), 7 if cmd in applied.REPL_ONLY else 14)
            for site in checks:
                self.assertEqual(site["observerStep"], site["step"] + 1)
                self.assertIn(site["scenario"], applied.SCENARIOS)

    def test_disposable_named_users_have_no_embedded_password_and_log_level_is_restored(self):
        for profile in ("replica", "router"):
            for factory in (applied.logged_writes, applied.accounts, applied.last):
                p = factory(profile, "labeled")
                controls = [s for s in p.steps if s.command == "setParameter"]
                self.assertEqual([c.request["logLevel"] for c in controls], [1, 0])
                self.assertTrue(all(c.on_member == (profile == "router") for c in controls))
                for s in p.steps:
                    if "pwd" in s.request:
                        self.assertIsInstance(s.request["pwd"], applied.FreshPassword)
                    if type(s) is applied.Application:
                        self.assertEqual(s.request["writeConcern"], {**applied.TARGET_WRITE,
                                                                     "provenance": "clientSupplied"})
                        self.assertFalse(s.on_member)
                self.assertEqual(p.steps[-1], controls[-1])
