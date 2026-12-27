from copy import deepcopy
from dataclasses import replace
import unittest

from mongo80 import api_stable_storage, api_stable_writes
from mongo80.terms import Contains, IfPresent, Number, Step, fail, ok
import sources
import stable_fields as stable
import stable_report as report


class StablePositions(unittest.TestCase):
    def test_unchecked_is_never_positive_for_visibility_or_restrictions(self):
        suites = [{"target": "mongodb", "failures": [{"history": "a", "step": 2}],
                   "uncheckedPositions": [{"history": "a", "step": 3}]},
                  {"target": "driver-model", "failures": [{"history": "b"}]}]
        self.assertEqual(report.missed_positions({"suites": suites}), {("a", 2), ("a", 3)})


class StableFields(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = sources.rows("declarations")
        cls.fields, cls.candidates = stable.inventory(cls.rows)

    def test_owners_and_unstable_ancestors(self):
        identities = [(f["command"], f["path"], f["symbol"]) for f in self.fields]
        self.assertEqual(len(set(identities)), 252)
        self.assertEqual(sum(f["command"] != "*" for f in self.fields), 232)
        self.assertEqual(len(self.candidates), 27)
        self.assertEqual(sum(bool(f["unstableParent"]) for f in self.fields), 15)
        for cmd, owner in (("find", "find"), ("ping", "*")):
            self.assertEqual([identities[i][0] for i in self.candidates[cmd] if identities[i][1] == "maxTimeMS"],
                             [owner])

    def test_bulk_operations_need_their_own_tag(self):
        payload = {"ops": [{"insert": 0, "document": {"update": 1}},
                           {"update": 0, "filter": {}, "multi": True},
                           {"delete": 0, "hint": "z"}]}
        self.assertTrue(stable.present(payload, "ops[].filter", "update"))
        self.assertFalse(stable.present(payload, "ops[].filter", "delete"))
        self.assertFalse(stable.present(payload, "ops[].hint", "update"))
        self.assertTrue(stable.present(payload, "ops[].hint", "delete"))
        payload["ops"][1]["delete"] = 0
        self.assertFalse(stable.present(payload, "ops[].filter", "update"))
        self.assertFalse(stable.present({"ops": [{"hint": "z", "delete": IfPresent(0)}]}, "ops[].hint", "delete"))

    def test_command_envelope_alone_cannot_establish_a_write(self):
        body = {"insert": "c", "documents": [{}], "apiStrict": True, "apiVersion": "1"}
        stmt = Step((), body, ok())
        self.assertIsNotNone(stable.admitted(stmt))
        for reply in (fail(), Contains({"ok": Number(1)}), ok(writeErrors=[{}]), ok(writeConcernError={})):
            self.assertIsNone(stable.admitted(replace(stmt, expect=reply)))
        for strict in (False, 1, "true"):
            self.assertIsNone(stable.admitted(replace(stmt, request={**body, "apiStrict": strict})))
        self.assertIsNone(stable.admitted(replace(stmt, request={**body, "apiVersion": "2"})))
        bulk = api_stable_writes.history("bulkWrite", "ops[].filter", "delete", driver=False, sequence=True)
        step = next(s for s in bulk.steps if s.command == "bulkWrite")
        self.assertEqual(stable.admitted(step)[0], "sequence")
        self.assertIsNone(stable.admitted(replace(step, expect=ok(nErrors=1))))

    def test_c_requires_the_monitored_command(self):
        h = api_stable_storage.clustered(False, driver=True)
        step = h.steps[1]
        self.assertEqual(stable.admitted(step)[0], "client")
        self.assertNotIn("apiStrict", step.request["command"])
        event, = step.expect.fields["events"]
        for events in ([], [event, event], [{**event, "name": "find"}], [{**event, "command": {}}]):
            reply = Contains({**step.expect.fields, "events": events})
            self.assertIsNone(stable.admitted(replace(step, expect=reply)))
        self.assertFalse(stable.present(Contains({"comment": IfPresent("optional")}), "comment"))

    def test_repeated_copy_failure_is_local_but_disqualifies_history(self):
        h = api_stable_storage.capped(driver=False)
        programs = {h.name: ("all", h)}
        recorded = stable.collect(programs, self.rows, {(h.name, 2)})
        failure = {"history": h.name, "step": 2, "command": "listCollections", "profile": h.profile}
        selections = [{"target": "mongodb", "suite": "all", "failures": []},
                      {"target": "mongodb", "suite": "copy", "failures": [failure]}]

        def verify(obj):
            return report.reconcile(obj, self.rows, set(programs), ["all"], selections)

        result = verify(recorded)
        counts = report.summary(result)
        self.assertEqual(counts["sites"], len(h.steps) - 1)
        self.assertEqual(counts["passed"], counts["sites"] - 1)
        self.assertEqual(counts["local"]["complete"], 0)
        result.update(source="s/", revision="a", contract="c", auditSHA256="b")
        for site in result["sites"]:
            site.update(line=1)
        self.assertIn("histories.sha256#L1", report.markdown(result))
        for change in ({"mode": "unknown"}, {"step": 4}, {"passed": True}, {"fields": [0]},
                       {"command": "create"}, {"history": "other"}, {"profile": "replica"}):
            edited = deepcopy(recorded)
            edited["sites"][0].update(change)
            edited["sitesSHA256"] = stable.fingerprint(edited["sites"])
            with self.assertRaises(ValueError, msg=change):
                verify(edited)
        edited = deepcopy(recorded)
        edited["sites"].pop()
        with self.assertRaises(ValueError):
            verify(edited)
