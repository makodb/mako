"""Boundaries for enforcing version declarations in a test-only process."""

from dataclasses import replace
import unittest

import contract
import run
import targets
from mongo80 import owners, replica, required_api as api, routing, stable
from mongo80.terms import Long, Violation, check


class RequiredApiTests(unittest.TestCase):
    def test_only_exact_private_schedules(self):
        cases = [*api.histories(), api.authenticated()]
        plans = [replica.bootstrap(), routing.bootstrap(), owners.bootstrap(), *cases]
        groups = list(run.deployments(plans))
        self.assertEqual(len(groups), len(cases))
        for profile, group in groups:
            self.assertTrue(api.isolated(group))
            altered = replace(group[-1], steps=group[-1].steps[:-1])
            self.assertFalse(api.isolated([*group[:-1], altered]))
            self.assertFalse(api.isolated([*group, group[-1]]))
            with self.assertRaisesRegex(ValueError, "required API|shard"):
                contract.validate([altered], {}, "client" if profile == "secure" else "wire")
            if len(group) == 2:
                self.assertFalse(api.isolated([group[-1]]))
        for target in ("memory", "durable"):
            with self.assertRaises(ValueError):
                targets.Deployment(target, None, None, api_fixture=True)

    def test_default_and_role_rejections(self):
        ordinary = api.ordinary()
        self.assertEqual([s.command for s in ordinary.steps], ["getParameter", "setParameter", "getParameter", "ping"])
        for step in ordinary.steps[:-1]:
            check(step.expect, {"ok": 0, "code": 72, "errmsg": "unavailable"}, {})
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1, "requireApiVersion": False}, {})
        config, config_check, shard, shard_check = api.members().steps
        self.assertTrue(config.on_member and config_check.on_member)
        self.assertIsInstance(shard, owners.DataStep)
        self.assertIsInstance(shard_check, owners.DataStep)
        self.assertEqual(shard.request, config.request)

    def test_omitted_version_precedes_cursor_mismatch(self):
        for profile in ("standalone", "replica", replica.ROUTER):
            steps = api.history(profile).steps
            reads = [s for s in steps if s.command == "getParameter"]
            self.assertEqual([s.expect.fields["requireApiVersion"] for s in reads], [False, True, False])
            self.assertEqual([s.request.get("apiVersion") for s in reads], [None, "1", None])
            failures = [s.command for s in steps if s.expect.fields.get("code") == api.LIMIT]
            txns = ["find", "getMore", "commitTransaction", "getMore", "abortTransaction"]
            self.assertEqual(failures, ["ping", "getMore"] + ([] if profile == "standalone" else txns))
            for step, after in zip(steps, steps[1:]):
                if step.expect.fields.get("code") != api.LIMIT:
                    continue
                with self.assertRaises(Violation):
                    check(step.expect, {"ok": 0, "code": 347, "errmsg": "cursor mismatch"}, {})
                body = {**step.request, **stable.V1}
                if step.command == "find":
                    self.assertEqual(body["txnNumber"], Long(0))
                    body["txnNumber"] = Long(1)
                self.assertEqual(body, after.request)

    def test_authenticated_declaration_is_on_the_application_client_only(self):
        steps = api.authenticated().steps
        i, = [i for i, s in enumerate(steps) if s.request["api"] == "mongoc_client_set_server_api"]
        self.assertEqual(steps[i - 1].request["api"], api.secure.OPEN)
        self.assertEqual(steps[i + 1].command, "connectionStatus")
        self.assertEqual(steps[-2].request["api"], api.secure.OPEN)
        self.assertEqual(steps[-1].command, "ping")
        events = [e for step in steps[i+1:-2] for e in step.expect.fields["events"]]
        self.assertEqual(sum(e["name"] == "getMore" for e in events), 2)
        for e in events:
            self.assertEqual(e["command"].fields["apiVersion"], "1")
            self.assertTrue({"apiStrict", "apiDeprecationErrors"} <= set(e["command"].absent))
        self.assertEqual(events[-1]["name"], "setParameter")
