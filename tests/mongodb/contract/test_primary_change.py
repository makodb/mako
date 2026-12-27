from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import driver
import run
import sources
import unified
from mongo80 import primary_change as model, replica, voters
from mongo80.terms import Long, Violation, check


class PrimaryChange(unittest.TestCase):
    def test_manual_and_driver_preconditions_are_distinct(self):
        registry = contract.rulebook()
        manual, published = model.histories()
        self.assertEqual(manual.steps[8].request["command"]["replSetStepDown"], 31)
        self.assertEqual(published.steps[8].request["command"]["replSetStepDown"], 30)
        self.assertIn(model.PUBLISHED, published.steps[8].rules)
        self.assertFalse(contract.mandatory_reviews([published], registry))
        self.assertFalse(contract.mandatory_reviews([manual], registry))
        row, = (r for r in sources.rows("unified") if r["suite"] == model.SUITE + ".json")
        self.assertEqual(row["history"], published.name)
        with self.assertRaisesRegex(ValueError, "invalid primary change profile"):
            unified.validate_links([row], {published.name: "replica", "pool-primary-change": "voters"}, set())
        entry, = (a for a in sources.rows("assertions") if a["suite"] == row["suite"])
        self.assertEqual([s["subject"] for s in entry["sites"] if s.get("observerHistory") == "pool-primary-change"],
                         ["assertEventCount"])

    def test_stepdown_gets_its_own_three_voters_and_administrator(self):
        groups = list(run.deployments(run.selected("primary-change", None)))
        self.assertEqual(groups, [(replica.VOTERS, [voters.bootstrap(), plan]) for plan in model.histories()])
        for _, (_, plan) in groups:
            uri = driver.connection_string((1001, 1002, 1003), plan, None)
            for value in ("heartbeatFrequencyMS=60000", "serverSelectionTimeoutMS=5000",
                          "directConnection=false", "w=majority", "replicaSet=specRS"):
                self.assertIn(value, uri)
            release, down, change = plan.steps[7:10]
            self.assertTrue(release.request["secondary"])
            self.assertFalse(down.request["secondary"])
            self.assertNotIn("force", release.request["command"])
            self.assertFalse(down.request["command"]["force"])
            self.assertEqual(change.request["timeoutMS"], 15000)

    def test_forced_or_retargeted_election_rejected_before_setup(self):
        plan = model.history(31)
        step = plan.steps[8]
        command = {**step.request["command"], "force": True}
        altered = replace(step, request={**step.request, "command": command})
        with patch.object(driver, "invoke") as start:
            for changed in (replace(plan, steps=(*plan.steps[:8], altered, *plan.steps[9:])),
                            replace(plan, profile="standalone"), replace(plan, heartbeat_ms=500)):
                with self.assertRaises(ValueError):
                    driver.observe(None, (1, 2, 3), changed)
                with self.assertRaises(ValueError):
                    driver.connection_string((1, 2, 3), changed, None)
            start.assert_not_called()

    def test_event_ids_bind_the_old_and_new_primaries(self):
        plan = model.history(31)
        before, record, _, _, wait, after = plan.steps[5:11]
        first, = before.expect.fields["events"]
        final, = after.expect.fields["events"]
        # Replica configuration ids can have the same numeric value as
        # an unrelated pool-local server id.
        env = {"leftId": 7}
        check(first["serverId"], Long(5), env)
        check(record.expect.fields["primary"], {"id": Long(5), "type": model.TYPE}, env)
        primary = wait.expect.fields["primary"]
        for wrong in ({"id": Long(5), "type": model.TYPE}, {"id": Long(7), "type": "ReplicaSetNoPrimary"},
                      {"id": 7, "type": model.TYPE}):
            with self.assertRaises(Violation):
                check(primary, wrong, dict(env))
        check(primary, {"id": Long(7), "type": model.TYPE}, env)
        check(final["serverId"], Long(7), env)
        with self.assertRaises(Violation):
            check(final["serverId"], Long(5), env)
        rows = [doc for step in (plan.steps[0], before, after) for doc in step.request["documents"]]
        check(plan.steps[-1].expect.fields["rows"], rows, {})
