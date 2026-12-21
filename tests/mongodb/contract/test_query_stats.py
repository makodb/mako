import unittest

import contract
import sources
from mongo80 import query_stats as stats
from mongo80.terms import GrantedActions, Violation, check


class QueryStatsTests(unittest.TestCase):
    def test_only_invalid_or_unauthorized_statistics_requests(self):
        plans = contract.compile_plans("query-stats")
        requests = [step for p in plans for step in p.steps if step.command == "aggregate"]
        self.assertEqual(len(requests), 5)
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
        self.assertEqual(sum("client.stats_grants" in s.rules for s in client.steps), 2)
        self.assertEqual(sum("client.stats_denied" in s.rules for s in client.steps), 1)
