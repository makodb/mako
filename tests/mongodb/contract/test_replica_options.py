from dataclasses import replace
import unittest

import contract
from mongo80 import encrypted_catalog, replica_options as profiles, voters
from mongo80.terms import Kind, Ref, Violation, check


class ReplicaOptions(unittest.TestCase):
    def test_member_mutations_never_control_the_deployment_on_rejection(self):
        plan = profiles.exercise()
        names = set()
        for pos in range(1, 31, 6):
            api, hello, status, wc, again, confirmed = plan.steps[pos:pos + 6]
            self.assertEqual(api.command, wc.command)
            names.add(api.command)
            self.assertEqual((hello, status), (voters.hello(api.via), voters.status(api.via)))
            self.assertEqual((again, confirmed), (hello, status))
            self.assertEqual(wc.via, api.via)
            self.assertEqual(api.expect.fields["code"].value, 323)
            self.assertEqual(wc.expect.fields["code"].value, 72)
            for denied in (api, wc):
                self.assertFalse(denied.member_event or denied.start_before or denied.fresh_client)
                self.assertFalse({"voter.step_down", "voter.freeze"}.intersection(denied.rules))
        self.assertEqual(names, {"replSetFreeze", "replSetStepDown", "replSetMaintenance",
                                 "replSetSyncFrom", "replSetAbortPrimaryCatchUp"})
        changed = replace(plan.steps[1], via="right")
        with self.assertRaisesRegex(ValueError, "three-voter schedule"):
            contract.validate([replace(plan, steps=(plan.steps[0], changed, *plan.steps[2:]))], contract.rulebook())

    def test_index_build_remains_pending_until_the_valid_quorum_request(self):
        plan = profiles.quorum()
        i, = [i for i, s in enumerate(plan.steps) if s.start_before]
        denied, hint, release, build = plan.steps[i - 3:i + 1]
        self.assertIn("api.strict", denied.rules)
        self.assertEqual(denied.request, {**release.request, "apiVersion": "1", "apiStrict": True})
        self.assertEqual(build.command, "createIndexes")
        self.assertIn("quorum.observe", plan.steps[i - build.start_before].rules)
        self.assertIn("quorum.unready", hint.rules)
        with self.assertRaises(Violation):
            check(hint.expect, {"ok": 1}, {})

    def test_rejected_compaction_preserves_queue_identity_and_contents(self):
        plan = profiles.compact()
        api, wc, original = [s for s in plan.steps if s.command == encrypted_catalog.COMPACT]
        self.assertEqual(api.request, {**original.request, "apiVersion": "1", "apiStrict": True})
        self.assertEqual(wc.request, {**original.request, "writeConcern": {"w": 1}})
        binding, *refs = [s.expect.fields["cursor"].fields["firstBatch"][0].fields["info"].fields["uuid"]
                          for s in plan.steps if "qe.rename" in s.rules]
        self.assertTrue(binding.fresh)
        self.assertEqual(refs, [Ref(binding.name, Kind.UUID)] * 2)
        self.assertIn("qe.compact", original.rules)
