import unittest

import contract
import sources
from mongo80 import query_grants, query_stats as stats
from mongo80.terms import GrantedActions, Violation, check


class QueryStatsTests(unittest.TestCase):
    def test_invalid_and_unauthorized_requests_accompany_all_access_decisions(self):
        plans = contract.compile_plans("query-stats")
        decisions = [p for p in plans if p.name.startswith(query_grants.PREFIX)]
        self.assertEqual({p.name: p for p in decisions}, {p.name: p for p in query_grants.histories()})
        requests = [step for p in plans if p not in decisions for step in p.steps if step.command == "aggregate"]
        self.assertEqual(len(requests), 6)
        for attempt in requests:
            if "api" in attempt.request:
                self.assertIs(attempt.expect.fields["success"], False)
                check(attempt.expect.fields["reply"], {"ok": 0, "code": 13, "errmsg": "denied"}, {})
                with self.assertRaises(Violation):
                    check(attempt.expect.fields["reply"], {"ok": 0, "code": 1, "errmsg": "unavailable"}, {})
            else:
                with self.assertRaises(Violation):
                    check(attempt.expect, {"ok": 1, "cursor": {}}, {})
        notices = sources.summary()["operatorNotices"]["aggregation/queryStats.txt"]
        self.assertTrue(notices["unsupported"][-1].endswith("unsupported-warning.rst#L3"))
        self.assertNotIn("Atlas only", notices)

    def test_builtin_grants_can_be_grouped_but_neither_can_be_missing(self):
        pattern = GrantedActions(stats.ACTIONS)
        first, second = stats.ACTIONS

        def entry(*actions):
            return {"resource": {"cluster": True}, "actions": list(actions)}

        check(pattern, [entry(first), entry(second)], {})
        check(pattern, [entry("unrelated", second, first)], {})
        check(pattern, [{"resource": {"anyResource": True}, "actions": list(stats.ACTIONS)}], {})
        for resource in ({"cluster": 1}, {"db": "", "collection": ""}, {"cluster": False}):
            with self.assertRaises(Violation):
                check(pattern, [{"resource": resource, "actions": list(stats.ACTIONS)}], {})
        for bad in ([], [entry(first)], [entry(second)], [entry(first, True, second)],
                    [entry(*stats.ACTIONS), {}], [{"actions": list(stats.ACTIONS)}]):
            with self.assertRaises(Violation):
                check(pattern, bad, {})

    def test_credential_setup_is_local_and_account_events_are_redacted(self):
        client = stats.access()
        self.assertEqual(client.profile, "secure")
        for step in client.steps:
            if step.command == "createUser":
                self.assertEqual(step.expect.fields["events"][0]["command"], {})
        self.assertEqual(sum("client.stats_grants" in s.rules for s in client.steps), 3)
        self.assertEqual(sum("client.stats_denied" in s.rules for s in client.steps), 1)

    def test_limited_reader_needs_a_second_action_for_transformed_statistics(self):
        client = stats.access()
        create, = [s for s in client.steps if "client.stats_limited" in s.rules]
        grants = [{"resource": {"cluster": True}, "actions": ["queryStatsRead"]}]
        self.assertEqual(create.request["command"]["privileges"], grants)
        identity, call = client.steps[-2:]
        info = identity.expect.fields["reply"].fields["authInfo"]
        check(info.fields["authenticatedUserPrivileges"], grants, {})
        with self.assertRaises(Violation):
            check(info.fields["authenticatedUserPrivileges"], grants + grants, {})
        self.assertIn("client.stats_transform_denied", call.rules)
        request = call.request["command"]["pipeline"][0]["$queryStats"]["transformIdentifiers"]
        self.assertEqual(request["hmacKey"].subtype, 8)
        self.assertEqual(request["algorithm"], "hmac-sha-256")
        with self.assertRaises(Violation):
            check(call.expect.fields["reply"], {"ok": 1}, {})
