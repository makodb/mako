"""The SCRAM cache model uses only symbolic input labels and field names."""

from copy import deepcopy
from dataclasses import replace
import unittest

from mongo80 import scram_prose as scram, scram_reconnect as model
from mongo80.terms import Unsupported
import reconnect_target
import run


class ReconnectTests(unittest.TestCase):
    def test_key_includes_every_input(self):
        key = model.CacheKey(1, 2, 4096, scram.SHA256)
        one = frozenset({"saltedPassword"})
        two = frozenset({"clientKey", "serverKey"})
        cache = model.remember({}, key, one)
        for other in (replace(key, password_label=2), replace(key, salt_label=1),
                      replace(key, iterations=8192), replace(key, mechanism=scram.SHA1)):
            cache = model.remember(cache, other, two)
        self.assertEqual(len(cache), 5)
        self.assertEqual(cache[key], one)
        self.assertEqual(model.remember(cache, key, one | two)[key], one | two)
        for changes in ({"iterations": False}, {"password_label": -1}, {"salt_label": b"data"},
                        {"mechanism": "other"}):
            with self.assertRaises(Unsupported):
                replace(key, **changes)

    def test_value_requires_a_complete_representation(self):
        key = model.CacheKey(1, 2, 4096, scram.SHA256)
        for names in ([], ["serverKey"], ["clientKey"], ["password"], ["clientKey", "serverKey", "password"]):
            with self.assertRaises(Unsupported):
                model.remember({}, key, frozenset(names))

    def test_changes_require_separate_private_fixtures(self):
        cases = model.histories()
        self.assertEqual(len(list(run.deployments(cases))), 5)
        bad = deepcopy(cases[0])
        bad.steps[0].request["updateBeforeSecond"] = "new"
        with self.assertRaises(ValueError):
            list(run.deployments([bad]))
        self.assertEqual([p.steps[0].request["updateBeforeSecond"] for p in cases],
                         [None, None, None, "new", "same"])

    def test_replay_counts_all_three_connections_and_users(self):
        plan = model.history("mechanisms")
        sample = {"commands": [["connectionStatus"]] * 3,
                  "users": [[{"user": "repeat", "db": "admin"}]] * 3,
                  "success": [True] * 3, "opened": [True] * 3, "discovery": 0,
                  "authenticated": {scram.SHA1: 1, scram.SHA256: 2}}

        def replay(value):
            rows = [{"history": plan.name, "sample": value}]
            reconnect_target.summarize(rows, [plan], [(plan.name, 1, None)])

        replay(sample)
        for change in ({"authenticated": {scram.SHA1: 0, scram.SHA256: 3}},
                       {"authenticated": {scram.SHA1: True, scram.SHA256: 2}},
                       {"users": [[], *sample["users"][1:]]}, {"commands": sample["commands"][:2]},
                       {"success": [True, False, True]}, {"discovery": 1}):
            with self.assertRaises(ValueError):
                replay({**sample, **change})
