from dataclasses import replace
from unittest.mock import patch
import unittest

import handshake_target
from mongo80 import handshake_env as model
from mongo80 import handshake_helpers as helpers
from mongo80.terms import Violation, check, same_pattern


class IndependentHandshakeTests(unittest.TestCase):
    def test_public_inputs_and_public_predicates_on_both_connections(self):
        plans = helpers.histories()
        self.assertEqual(len(plans), 44)
        self.assertEqual(len(set(p.name for p in plans)), len(plans))
        for p, source in zip(plans, (*model.histories(), *model.agent_histories()), strict=True):
            step, = p.steps
            self.assertEqual(step.request["variables"], dict(source.variables))
            first = source.steps[0].expect.fields["initialHandshake"][0].fields["environment"]
            for item in step.expect["initialHandshake"]:
                self.assertTrue(same_pattern(item["environment"], first))
        self.assertEqual([p.index for p in plans if helpers.PRIORITY in p.steps[0].rules], [10])

    def test_no_credit_for_missing_second_handshake_or_unpopulated_agent(self):
        step, = helpers.histories()[14].steps
        fields = {"clientBytes": 512, "environment": {"docker": False, "env": {"agent": "claude_code"}}}
        check(step.expect, {"hello": True, "initialHandshake": [fields, fields]}, {})
        for hellos in ([fields], [fields, {**fields, "environment": {"docker": False}}],
                       [{**fields, "clientBytes": 513}, fields]):
            with self.assertRaises(Violation):
                check(step.expect, {"hello": True, "initialHandshake": hellos}, {})

    def test_unregistered_values_do_not_start_a_process(self):
        p = helpers.histories()[0]
        step, = p.steps
        arg = replace(step, request={**step.request, "variables": {"OTHER": "value"}})
        with patch("subprocess.run") as run:
            for port, plan in ((True, p), (0, p), (23, replace(p, steps=(arg,)))):
                with self.assertRaises(ValueError):
                    handshake_target.observe(port, plan)
            run.assert_not_called()
