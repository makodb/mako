"""Check unsupported connection options without changing the client's API declaration."""

from dataclasses import replace
import unittest

import contract
import driver
from mongo80 import api_peer, api_uri, stable_client
from mongo80.terms import Violation, check


class VersionedConnection(unittest.TestCase):
    def test_uri_never_changes_a_declared_version(self):
        plans = list(api_uri.histories())
        self.assertEqual(len(plans), len(api_uri.OPTIONS) * len(api_peer.CONFIGS))
        rules = contract.rulebook()
        used = {k for plan in plans for step in plan.steps for k in step.rules}
        contract.validate(plans, {k: rules[k] for k in used}, "client")
        for plan in plans:
            uri = driver.connection_string(27017, plan, None)
            extra = api_uri.option_text(plan)
            if extra:
                self.assertTrue(uri.endswith("&" + extra))
            first = plan.steps[0]
            config = first.request.get("serverApi")
            expected = stable_client.api_fields(config)
            self.assertEqual(first.expect.fields["unsupportedUriOptions"], len(extra.split("&")) if extra else 0)
            self.assertEqual([s.command for s in plan.steps[-2:]], ["ping", "find"])
            for call in plan.steps[-2:]:
                event, = call.expect.fields["events"]
                body = event["command"]
                self.assertTrue(set(expected.absent).issubset(body.absent))
                self.assertEqual({k: body.fields[k] for k in expected.fields}, expected.fields)

    def test_omit_version_and_explicit_false_are_distinct(self):
        for index in (0, 4):
            call = api_uri.trial("folded", index).steps[-2]
            event = call.expect.fields["events"][0]
            body = event["command"]
            check(body, body.fields, {})
            with self.assertRaises(Violation):
                check(body, {**body.fields, "apiStrict": True}, {})

    def test_edited_uri_is_not_forwarded(self):
        plan = api_uri.trial("strict", 2)
        first, *steps = plan.steps
        req = {**first.request, api_uri.SETTING: "apiStrict=true&retryWrites=true"}
        for bad in (replace(plan, steps=(replace(first, request=req), *steps)),
                    replace(plan, name=plan.name + "_altered"), replace(plan, steps=plan.steps[:-1])):
            with self.assertRaisesRegex(ValueError, "API connection string history"):
                driver.connection_string(27017, bad, None)
