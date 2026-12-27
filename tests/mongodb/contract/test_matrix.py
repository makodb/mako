from collections import Counter
import unittest

import command_evidence
import command_report
import contract
import offline_checks
import deployment_scope
import input_report
import matrix
import reply_evidence
import sources
import stable_report
import stable_restrictions
from mongo80.terms import Contains, OneOf, fail, ok


class MatrixTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.report = offline_checks.planned()
        cls.data = cls.report["matrix"]

    def test_command_evidence_reconciles_with_the_planned_matrix(self):
        # Exercise the structural upper bound without using a target report.
        suites = {suite: contract.compile_plans(suite) for suite in ("all", *contract.PRIVATE_SUITES)}
        sites = command_evidence.Sites(suites, contract.LOCAL_SUITES)
        for suite, plans in suites.items():
            for plan in plans:
                sites.record(suite, plan, len(plan.steps), set())
        with self.assertRaises(ValueError):
            sites.functions()
        for suite, plans in contract.local_cases().items():
            sites.local(suite, plans, [p.name for p in plans])
        result = sites.collect()
        for name, count in (("libbsonTime", len(sources.rows("bson_time"))), ("libbsonVectors", 11),
                            ("libbsonProse", len(sources.rows("bson_prose_api"))), ("libbsonCorpus", 5)):
            self.assertEqual(result["functions"][name], {"planned": count, "passed": count, "uncredited": []})
        verified = command_report.reconcile(result, list(sources.rows("commands")), set(sites.programs), set())
        self.assertTrue(verified["eventExamples"])
        self.assertEqual(verified["active"], 158)
        self.assertEqual(verified["missingEvents"], [])
        for command, row in verified["commands"].items():
            if row["scope"] == "removed":
                continue
            site = row["eventExample"]
            _, h = sites.programs[site["history"]]
            step = h.steps[site["step"] - 1]
            event = step.expect.fields["events"][site["event"] - 1]
            named = event["name"]
            if command == "authenticate":
                self.assertEqual(event["database"], "$external")
                self.assertEqual(event["command"], {})
            self.assertEqual(command, "hello" if named in ("isMaster", "ismaster") else named)
        self.assertEqual(len(result["strictEvidence"]["sites"]), 208)
        self.assertTrue(all(not site["missed"] for site in result["strictEvidence"]["sites"]))
        selections = [{"target": "mongodb", "suite": name, "failures": []} for name in suites]
        stable = stable_report.reconcile(result["stableEvidence"], sources.rows("declarations"), set(sites.programs),
                                         set(suites), selections)
        stable.update(stable_restrictions.reconcile(result["stableRestrictions"], sources.rows("declarations"),
                                                     stable["sites"], set(sites.programs), set()))
        totals = stable_report.summary(stable)
        import stable_visibility
        boundaries = stable_visibility.reconcile(result["stableVisibility"], stable["fields"],
                                                  stable["sites"], set(sites.programs), set())
        self.assertEqual(len(boundaries), 6)
        self.assertEqual(sum(len(pair["fields"]) for pair in boundaries), 18)
        self.assertTrue(all(pair[k]["passed"] for pair in boundaries for k in ("wire", "client")))
        with self.assertRaisesRegex(ValueError, "changed attribution"):
            stable_visibility.reconcile(boundaries[1:], stable["fields"], stable["sites"], set(sites.programs), set())
        one = boundaries[0]["client"]
        missed = {(one["history"], one["step"])}
        with self.assertRaisesRegex(ValueError, "changed attribution"):
            stable_visibility.reconcile(boundaries, stable["fields"], stable["sites"], set(sites.programs), missed)
        self.assertEqual(totals["local"]["planned"], 212)
        self.assertEqual(totals["generic"]["planned"], 20)
        self.assertEqual(totals["restricted"]["fields"], 20)
        self.assertEqual(totals["local"]["declarations"], 232)
        self.assertEqual(totals["generic"]["declarations"], 20)
        self.assertEqual(totals["local"]["both"], 197)
        self.assertEqual(totals["generic"]["both"], 17)
        self.assertGreaterEqual(totals["local"]["sequence"], 61)
        self.assertEqual(totals["sites"], totals["passed"])
        inputs = result["inputEvidence"]
        definitions = input_report.inventory(sources.rows("declarations"))
        input_report.reconcile(inputs, definitions, set(sites.programs), set(suites), {})
        totals = inputs["totals"]
        audit = self.report["declarations"]["bsonInputs"]
        self.assertEqual(totals["outsideOccurrences"], audit["rejected"])
        self.assertEqual(totals["paths"], audit["paths"])
        self.assertEqual(totals["rejection"], audit["pathsWithRejection"])
        self.assertEqual(totals["passedRejection"], totals["rejection"])
        self.assertEqual(totals["positiveTags"], 6 * 21)
        self.assertEqual(totals["paired"], totals["passedPair"])
        self.assertGreaterEqual(totals["paired"], 707)
        self.assertEqual(totals["scheduled"], totals["passedScheduled"])
        self.assertEqual(totals["additionalScheduled"], 20)
        self.assertEqual(totals["restricted"], totals["passedOmission"])
        self.assertEqual(totals["passedOmission"], 12)
        self.assertEqual(totals["paired"] + totals["additionalScheduled"] + totals["restricted"],
                         totals["rejection"])
        options = result["optionEvidence"]
        planned = self.report["optionEvidence"]
        self.assertEqual((options["cells"], options["distinct"]), (461, 460))
        self.assertEqual((planned["cells"], planned["distinct"]), (461, 460))
        for key, counts in options["totals"].items():
            self.assertEqual(counts["planned"], counts["passed"])
            self.assertEqual({"planned": counts["planned"]}, planned["totals"][key])
        for name, row in self.data["commands"].items():
            page = result["commands"][name]
            self.assertEqual(page.get("planned", {}), row["outcomes"])
            self.assertEqual(page.get("passed", {}), row["outcomes"])
            self.assertEqual(page.get("requiredEvents", {}).get("passed", 0), sum(row["events"].values()))
        for family, count, planned in (("releaseInputs", 688, 674), ("releaseReplies", 512, 401),
                                       ("manualOptions", 461, 456), ("manualResults", 145, 143)):
            totals = result["paths"][family]
            self.assertEqual((totals["total"], totals["passedPositive"]), (count, planned))
        self.assertEqual(result["functions"]["callable"]["uncredited"], [])
        self.assertEqual(result["paths"]["releaseReplies"], {
            "total": 512, "plannedPositive": 401, "passedPositive": 401, "excludedByParent": 64,
            "passedConditional": 22, "passedOmission": 25})
        self.assertEqual(result["paths"]["genericReplies"], {
            "total": 19, "plannedPositive": 16, "passedPositive": 16, "passedConditional": 1,
            "passedOmission": 2})
        self.assertEqual(result["paths"]["genericInputs"], {
            "total": 60, "plannedPositive": 60, "passedPositive": 60})
        self.assertEqual(result["paths"]["manualResults"]["passedConditional"], 2)
        conditions = result["replyConditions"]
        self.assertEqual(len(conditions), 56)
        self.assertEqual(sum(len(r.get("excludedChildren", ())) for r in conditions), 64)
        self.assertEqual(sum("requiredAt" in r for r in conditions), 4)
        parent, = [r for r in conditions if r["command"] == "find" and r["path"] == "cursors"]
        self.assertEqual((parent["status"], parent["rule"]), ("forbidden", "cursor.ordinary"))
        self.assertIn("cursors[].cursor.id", parent["excludedChildren"])
        self.assertFalse(any(r["command"] == "find" and r["path"] == "cursors[].cursor.id" for r in conditions))
        for row in conditions:
            for hit in row["positions"].values():
                self.assertGreater(hit["passed"], 0)
                self.assertEqual(hit["passed"], hit["planned"])
                self.assertIn("history", hit["example"])
        self.assertEqual(result["functions"]["public"], len(self.data["publicFunctions"]))
        self.assertGreater(result["planned"]["optionalEvents"], 0)
        self.assertNotIn("optionalEvents", result["passed"])
        operators = result["operators"]
        roles = operators["roles"]
        self.assertEqual({key: row["total"] for key, row in roles.items()},
                         {"expression": 154, "group": 23, "pipeline": 47, "projection": 3,
                          "query": 39, "update": 22, "window": 32})
        self.assertEqual(sum(row["passedOK"] for row in roles.values()), 319)
        self.assertEqual(sum(row["passedC"] for row in roles.values()), 320)
        self.assertEqual(list(operators["formsWithGaps"]), ["expression $vectorSearch"])

    def test_conditional_credit_stays_with_its_named_rule_and_command(self):
        from mongo80.terms import Step
        ordinary = Step(("cursor.ordinary",), {"find": "t"}, Contains(ok().fields, ("cursors",)))
        unrelated = Step(("other",), {"find": "t"}, ordinary.expect)
        hello = Step(("reply",), {"hello": 1}, ok(readOnly=True))
        site = {"suite": "all", "history": "test", "step": 1, "profile": "standalone", "verified": True}
        requests = {"find": [(ordinary, dict(site, verified=False)), (unrelated, site)], "hello": [(hello, site)]}
        self.assertEqual(reply_evidence.positions(requests, "find", "cursors", "forbidden", rule="cursor.ordinary"),
                         {"planned": 1, "passed": 0})
        with self.assertRaises(ValueError):
            reply_evidence.positions(requests, "find", "cursors[].cursor.id", "forbidden")
        with self.assertRaises(ValueError):
            reply_evidence.positions(requests, "*", "readOnly", "required", generic=True)

    def test_totals_reconcile_with_command_selection(self):
        report = self.report
        records = report["fields"]
        for name, entry in records.items():
            profiles = entry["deployments"]["outcomesByProfile"]
            self.assertEqual(sum(v["count"] for group in profiles.values() for v in group.values()),
                             entry["rawOperations"], name)
            for profile, outcomes in profiles.items():
                self.assertTrue(all(v["example"]["profile"] == profile for v in outcomes.values()))
                self.assertEqual(sum(v["count"] for v in outcomes.values()),
                                 report["matrix"]["commands"][name]["wire"][profile])
        for name in deployment_scope.ATLAS_SEARCH:
            profiles = records[name]["deployments"]["outcomesByProfile"]
            self.assertEqual({k for k, v in profiles.items() if "ok" in v}, {"search-peer"})

    def test_reply_scopes_identify_witnesses_without_promoting_absences(self):
        release = self.report["declarations"]
        self.assertEqual(release["replyScope"], {
            "paths": {"conditional": 25, "mixed": 4, "excluded": 64, "forbidden": 27}, "rules": 21,
            "conditionalChecks": {"command": 123, "generic": 5, "manual": 16}})
        fields = self.report["fields"]
        find = {r["path"]: r for r in fields["find"]["release"]["replies"]}
        self.assertEqual(find["cursors"]["scope"]["rule"], "cursor.ordinary")
        child = find["cursors[].cursor.id"]
        self.assertEqual(child["scope"], {"excludedBy": "cursors", "rule": "cursor.ordinary"})
        self.assertEqual(child["occurrences"], 0)
        generic = {r["path"]: r for r in release["genericReplies"]}
        self.assertEqual(set(generic["additionalParticipants"]["scope"]["witnesses"]), {"insert", "find"})
        positive = generic["additionalParticipants"]["scope"]["requiredAt"]
        self.assertEqual((positive["command"], positive["rule"]), ("aggregate", "enlist.internal"))
        analysis = {r["path"]: r for r in fields["analyzeShardKey"]["release"]["replies"]}
        note = analysis["keyCharacteristics.note"]["scope"]
        self.assertEqual((note["rule"], note["requiredAt"]["rule"]), ("analysis.direction", "orphan.note"))
        hello = {r["path"]: r for r in fields["hello"]["release"]["replies"]}
        for key in ("cwwc", "isImplicitDefaultMajorityWC"):
            self.assertEqual(hello[key]["scope"]["requiredAt"]["rule"], "admit.hello")
            self.assertIn("hello", hello[key]["scope"]["witnesses"])
        checks = next(r for r in fields["lockInfo"]["fields"] if r["path"] == "convertMode")["replyBindings"]
        self.assertEqual([r["scope"]["rule"] for r in checks], ["locks.queues", "locks.queues"])

    def test_each_active_command_has_a_required_error(self):
        rows = self.data["commands"]
        active = {k for k, v in rows.items() if not v["removed"]}
        denied = {k for k, v in rows.items() if v["outcomes"].get("error")}
        self.assertEqual(denied, active)
        self.assertEqual(len(active), 158)
        other = {k for k in denied if not rows[k]["outcomes"].get("ok")}
        self.assertEqual(other, {"logApplicationMessage", "getAuditConfig", "setAuditConfig", "shutdown"})
        self.assertEqual(rows["cleanupReshardCollection"]["outcomes"]["ok"], 1)
        self.assertEqual(matrix.outcome(OneOf((fail(26), fail(73)))), "error")
        self.assertEqual(matrix.outcome(OneOf((ok(), fail(73)))), "alternative")

    def test_strict_v1_membership_counts_only_the_expected_command_outcome(self):
        report = self.report
        stats = report["declarations"]["strictAPI"]
        self.assertEqual((stats["listed"], stats["listedChecked"]), (26, 26))
        self.assertEqual((stats["additional"], stats["additionalChecked"]), (1, 1))
        self.assertEqual(stats["outside"], 131)
        self.assertGreaterEqual(stats["outsideChecked"], 128)
        checks = {k: v["strictAPI"] for k, v in report["fields"].items() if not v["removed"]}
        audit = {"getAuditConfig", "setAuditConfig", "logApplicationMessage"}
        self.assertEqual({k for k, v in checks.items() if not v["checked"]}, audit)
        concerns = {k: report["fields"][k]["writeConcern"] for k in checks}
        self.assertEqual({k for k, v in concerns.items() if v["ordinary"]["decision"] == "unsupported"
                          and not v["observations"].get("unsupported")}, audit)
        self.assertEqual({k for k, v in checks.items() if v["v1"] and not v["manual"]}, {"bulkWrite"})
        for cmd in ("create", "find", "aggregate", "bulkWrite"):
            self.assertEqual(checks[cmd]["required"], "success")
            self.assertIn("strictError", checks[cmd]["examples"])
            self.assertIn("success", checks[cmd]["examples"])
        for cmd in ("startSession", "serverStatus", "replSetReconfig", "commitReshardCollection"):
            self.assertFalse(checks[cmd]["v1"])
            self.assertEqual(checks[cmd]["required"], "strictError")
            self.assertTrue(checks[cmd]["checked"])
            self.assertGreater(checks[cmd]["examples"]["strictError"]["step"], 0)

    def test_result_tables_follow_nested_scopes_and_cross_command_notes(self):
        paths = {}
        for name, command in self.report["fields"].items():
            for field in command["fields"]:
                if field["role"] == "result":
                    self.assertTrue(field["evidence"])
                    for check in field["replyBindings"]:
                        key = (check["command"], check["path"])
                        self.assertNotIn(key, paths)
                        paths[key] = check["status"]
                        if check["status"] == "required":
                            self.assertGreater(check["examples"]["required"]["step"], 0)
        totals = self.report["declarations"]["manualResults"]
        self.assertEqual(totals["rows"], 138)
        self.assertEqual(len(paths), 145)
        self.assertEqual(dict(Counter(paths.values())), {k: v for k, v in totals.items() if k != "rows"})
        self.assertEqual({k for k, v in paths.items() if v == "conditional"},
                         {("lockInfo", f"lockInfo[].{q}[].convertMode") for q in ("pending", "granted")})
        self.assertEqual(totals, {"rows": 138, "required": 143, "conditional": 2})
        self.assertEqual(sum(cmd == "replSetGetStatus" and key.startswith("initialSyncStatus.initialSyncAttempts[].")
                             for cmd, key in paths), 6)
        for cmd, path in (("transitionToDedicatedConfigServer", "firstNonEmptyCollection"),
                          ("replSetGetConfig", "$clusterTime"), ("bulkWrite", "cursor.firstBatch[].errmsg"),
                          ("listCollections", "cursor.firstBatch[].idIndex"), ("listShards", "shards[].tags"),
                          ("top", "totals.{namespace}.queries"), ("findAndModify", "lastErrorObject.upserted")):
            self.assertEqual(paths[cmd, path], "required")

    def test_each_current_page_has_a_first_element_predicate(self):
        stats = self.report["declarations"]["firstArguments"]
        self.assertEqual((stats["table"], stats["inputs"], stats["alternate"], stats["supplement"]),
                         (92, 38, 3, 25))
        self.assertEqual(stats["witnessed"], 158)
        self.assertEqual(stats["positive"], sum(bool(c["outcomes"].get("ok"))
                                                for c in self.data["commands"].values()))
        self.assertEqual(stats["supplied"] + stats["malformed"],
                         sum(sum(p["wire"].values()) for p in self.data["commands"].values()))
        for name, entry in self.report["fields"].items():
            if entry["removed"]:
                self.assertNotIn("firstArgument", entry)
                continue
            slot = entry["firstArgument"]
            with self.subTest(name=name):
                self.assertEqual(name, slot["path"])
                self.assertGreater(slot["line"], 0)
                self.assertTrue(slot["form"] and slot["source"] and slot["outcomes"])
                self.assertEqual(sum(slot["spellings"].values()), entry["rawOperations"])
                self.assertEqual(sum(slot["outcomes"].values()) + len(slot["malformed"]), entry["rawOperations"])
                self.assertEqual(sum(slot["release"].values()), entry["rawOperations"])
                self.assertNotIn("unresolved", slot["release"])
        for key, alias in self.report["declarations"]["aliases"].items():
            names = self.report["fields"][alias["command"]]["firstArgument"]["spellings"]
            self.assertGreaterEqual(names[key], len(alias["success"]))
        for key in ("hello", "ismaster", "isMaster"):
            self.assertGreater(self.report["fields"]["hello"]["firstArgument"]["spellings"][key], 0)

    def test_every_profile_reconciles_without_double_counting_driver_events(self):
        total = self.report["generated"]
        profiles = self.data["profiles"]
        self.assertEqual(sum(p["histories"] for p in profiles.values()), total["histories"])
        self.assertEqual(sum(p["clientCalls"] + p["shellCalls"] + p["wireSteps"] + p["legacyHandshakes"]
                             + p["transactionPreparations"] + p["linkedCalls"]
                             for p in profiles.values()), total["steps"])
        # Three classification cases and two states per data-key and key lookup fixture.
        self.assertEqual(sum(p["linkedCalls"] for p in profiles.values()), 3 + 2 * 9 + 2 * 10)
        self.assertEqual(total["linkedEncryptionCalls"], ["mongocrypt_ctx_datakey_init",
                                                           "mongocrypt_ctx_encrypt_init",
                                                           "mongocrypt_ctx_explicit_encrypt_init"])
        self.assertEqual(sum(p["transactionPreparations"] for p in profiles.values()),
                         total["transactionPreparations"])
        self.assertGreater(total["transactionPreparations"], 0)
        self.assertNotIn("prepareTransaction", total["partialCommands"])
        self.assertEqual(sum(p["legacyHandshakes"] for p in profiles.values()), total["legacyHandshakes"])
        self.assertEqual(total["legacyHandshakes"], 6)
        self.assertNotIn("isMaster", total["partialCommands"])
        commands = list(self.data["commands"].values())
        apis = list(self.data["publicFunctions"].values())
        self.assertEqual(len(commands), self.report["inventory"]["commandPages"])
        self.assertEqual(len(apis), self.report["inventory"]["publicFunctions"])
        for name, counts in profiles.items():
            self.assertEqual(sum(c["wire"][name] for c in commands), counts["wireSteps"])
            self.assertEqual(sum(c["helperCalls"][name] for c in commands), counts["shellCalls"])
            for kind in ("events", "optionalEvents"):
                self.assertEqual(sum(c[kind][name] for c in commands), counts[kind])
            self.assertEqual(sum(api["calls"][name] for api in apis), counts["clientCalls"])
            self.assertEqual(sum(api["callbackCalls"][name] for api in apis), counts["callbackCalls"])
        self.assertEqual({a["name"] for a in apis if a["callbackCalls"]}, set(total["callbackGetters"]))
        self.assertEqual({a["name"] for a in apis if a["calls"] or a["callbackCalls"]},
                         set(total["partialClientCalls"]))
        per_rule = {k: sum(p.values()) for k, p in self.data["ruleWitnesses"].items()}
        self.assertEqual(per_rule, self.report["witnessesByRule"])
        self.assertTrue(set(self.report["sourceReviews"]).isdisjoint(per_rule))

    def test_local_calls_and_header_only_declarations_are_disjoint(self):
        rows = self.data["publicFunctions"]
        for name, row in rows.items():
            local = {suite: group["calls"][name] for suite, group in self.report["driverLocal"]["suites"].items()
                     if name in group["calls"]}
            self.assertEqual(local, row["localCalls"])
            if row["calls"] or row["callbackCalls"]:
                self.assertEqual(row["selection"], "deployment")
            elif local:
                self.assertEqual(row["selection"], "local")
        self.assertEqual(rows["mongoc_log"]["selection"], "local")
        missing = {name: row["selection"] for name, row in rows.items()
                   if row["selection"] not in ("local", "deployment")}
        self.assertEqual(missing, {"mongoc_cursor_get_hint": "declaration-only",
                                   "mongoc_cursor_set_hint": "declaration-only"})
        item = dict(rows["mongoc_cursor_get_hint"], calls={"standalone": 1})
        with self.assertRaisesRegex(ValueError, "declaration-only"):
            matrix.annotate_functions({item["name"]: item}, self.report["driverLocal"])

    def test_collection_method_calls_cannot_satisfy_the_raw_command(self):
        row = self.data["commands"]["analyzeShardKey"]
        self.assertEqual(row["helperCalls"], {"replica": 9, "standalone": 1})
        self.assertEqual(self.report["generated"]["shellCalls"], 10)
        patterns = [s for p in contract.compile_plans("candidate-keys") for s in p.steps
                    if s.command == "analyzeShardKey"]
        self.assertEqual([matrix.outcome(s.expect) for s in patterns if "api" not in s.request],
                         ["error"] * 30 + ["ok"] * 3)
        self.assertEqual([s.expect.fields["success"] for s in patterns if "api" in s.request],
                         [False] * 30 + [True] * 3)
        self.assertEqual(row["wire"], {"replica": 68, "router": 1, "two-shards": 25, "standalone": 1})
        declarations = [s for p in contract.compile_plans("declaration-queries") for s in p.steps
                        if s.command == "analyzeShardKey"]
        self.assertEqual([matrix.outcome(s.expect) for s in declarations if "api" not in s.request],
                         ["error", "ok"] * 3)
        self.assertEqual([s.expect.fields["success"] for s in declarations if "api" in s.request],
                         [False, True] * 2)
        calls = [s for p in contract.compile_plans("operational-options") for s in p.steps
                 if s.command == "analyzeShardKey"]
        self.assertEqual([matrix.outcome(s.expect) for s in calls], ["error", "error", "ok"])
        self.assertEqual(row["events"], {"replica": 38})
        self.assertEqual(row["status"], "partial")
        self.assertIn("analyzeShardKey", self.report["generated"]["partialCommands"])

    def test_command_classification_preserves_removed_and_partial_status(self):
        commands = self.data["commands"]
        self.assertEqual(commands["getLastError"]["status"], "removed")
        self.assertEqual(commands["find"]["status"], "partial")
        self.assertGreater(commands["find"]["wire"]["standalone"], 0)
        self.assertGreater(commands["getMore"]["events"]["replica"], 0)
        self.assertGreater(commands["killCursors"]["optionalEvents"]["replica"], 0)
        self.assertGreater(commands["getParameter"]["recoverySteps"], 0)
        self.assertIn("updates[].sort", commands["update"]["suppliedOptions"])
        self.assertEqual(sum(c["status"] == "open" for c in commands.values()),
                         self.report["generated"]["withoutHistory"])
        row = {**commands["find"], "outcomes": Counter(error=1)}
        self.assertEqual(matrix.disposition(row), "rejection only")
        with self.assertRaisesRegex(ValueError, "removed"):
            matrix.disposition({**row, "removed": "5.0"})

    def test_outcomes_describe_envelopes_only(self):
        self.assertEqual(matrix.outcome(OneOf((ok(), ok(value=3)))), "ok")
        self.assertEqual(matrix.outcome(OneOf((ok(), fail()))), "alternative")
        self.assertEqual(matrix.outcome(None), "silent")
        self.assertEqual(matrix.outcome(fail(2)), "error")
        with self.assertRaises(ValueError):
            matrix.outcome(Contains({}))

    def test_source_scope_is_independent_of_witness_status(self):
        for name, status, label in (("unsetSharding", "removed", "internal"),
                                    ("currentOp", "partial", "deprecated 6.2"),
                                    ("dropSearchIndex", "partial", "Atlas only"),
                                    ("lockInfo", "partial", "internal"),
                                    ("whatsmyuri", "partial", "internal"),
                                    ("applyOps", "partial", "internal")):
            entry = self.data["commands"][name]
            self.assertEqual(entry["status"], status)
            self.assertIn(label, entry["notices"])
            self.assertEqual(self.report["fields"][name]["notices"], entry["notices"])
            link, = matrix.notice_links(entry["notices"])
            self.assertIn("[" + label + "](https://github.com/mongodb/docs/blob/", link)
            self.assertTrue(link.endswith(entry["notices"][label][-1].removeprefix("manual/") + ")"))

    def test_uncited_pages_and_operator_notices_share_one_table(self):
        output = "\n".join(matrix.markdown(self.report))
        notices = self.report["inventory"]["operatorNotices"]
        for name, rules in self.report["operatorSources"].items():
            show = name in notices or not rules
            self.assertEqual(output.count(f"| `{name}` |"), int(show), name)
            for link in matrix.notice_links(notices.get(name, {})):
                self.assertIn(link, output)

    def test_summary_renders_every_command_exactly_once(self):
        output = "\n".join(matrix.markdown(self.report))
        self.assertIn(self.report["specSHA256"][:16], output)
        self.assertIn("pipeline $vectorSearch", output)
        self.assertIn("expression $vectorSearch", output)
        self.assertIn("window-functions", output)
        for name in self.data["commands"]:
            self.assertEqual(output.count(f"| `{name}` |"), 1, name)
