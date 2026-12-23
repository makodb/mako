from dataclasses import replace
import unittest

import contract
import run
import sources
from mongo80 import api_exclusions as cases, owners, routing, stable
from mongo80.terms import IfPresent, Violation, check, same_pattern


class ExcludedCommands(unittest.TestCase):
    def test_local_mutations_check_old_state_before_running_the_control(self):
        commands = set()
        for build in (cases.graph, cases.user, cases.copies, cases.rename, cases.js):
            steps = build().steps
            for i, step in enumerate(steps):
                if "api.strict" in step.rules:
                    commands.add(step.command)
                    before, after, control = steps[i - 1], steps[i + 1], steps[i + 2]
                    self.assertTrue(same_pattern(before, after))
                    original = {k: v for k, v in step.request.items() if k not in stable.STRICT}
                    self.assertTrue(same_pattern(original, control.request))
                    self.assertEqual({k: step.request[k] for k in stable.STRICT}, stable.STRICT)
                    self.assertEqual(step.expect.fields["code"].value, 323)
        self.assertEqual(len(commands), 16)

    def test_config_membership_and_name_are_bound(self):
        plan = cases.router()
        strict, clean = [s for s in plan.steps if s.command == "cleanupOrphaned"]
        self.assertTrue(strict.on_member and clean.on_member)
        self.assertEqual(strict.request, {**clean.request, **stable.STRICT})
        self.assertTrue(all(not s.on_member for s in plan.steps if s.command != "cleanupOrphaned"))
        for change in (replace(strict, request={**strict.request, "cleanupOrphaned": "elsewhere.items"}),
                       replace(strict, on_member=False)):
            with self.assertRaisesRegex(ValueError, "config member"):
                contract.validate([replace(plan, steps=tuple(change if s is strict else s for s in plan.steps))],
                                  contract.rulebook())

    def test_admin_calls_are_confined_to_the_two_bound_shards(self):
        plan = cases.cluster()
        denied = {s.command: s for s in plan.steps if "api.strict" in s.rules}
        self.assertEqual(set(denied), {"addShard", "removeShard", "moveChunk", "moveRange",
                                      "transitionToDedicatedConfigServer"})
        self.assertEqual(denied["addShard"].request["addShard"], owners.ADDRESS)
        self.assertEqual(denied["removeShard"].request["removeShard"], owners.SHARD)
        self.assertEqual(cases.primary().steps[2].request["to"], owners.SHARD)
        original = denied["addShard"]
        changed = replace(original, request={**original.request, "addShard": routing.CONFIG})
        with self.assertRaisesRegex(ValueError, "two-shard schedule"):
            contract.validate([replace(plan, steps=tuple(changed if s is original else s for s in plan.steps))],
                              contract.rulebook())
        for command in ("moveRange", "moveChunk"):
            i, j = [i for i, s in enumerate(plan.steps) if s.command == command]
            self.assertEqual(plan.steps[i].request, {**plan.steps[j].request, **stable.STRICT})
            self.assertTrue(any(s.request.get("find") == "chunks" for s in plan.steps[i + 1:j]))
            self.assertTrue(any("interval.rows" in s.rules for s in plan.steps[i + 1:j]))

    def test_only_the_fixed_ownership_schedule_can_continue_after_an_unexpected_result(self):
        plan = cases.primary()
        _, previous, strict, unchanged, regular, final = plan.steps
        self.assertEqual(strict.request, {**regular.request, **stable.STRICT})
        self.assertEqual(previous.expect, unchanged.expect)
        self.assertEqual(previous.request, final.request)
        self.assertNotEqual(unchanged.expect, final.expect)
        self.assertEqual([i for i in range(8) if run.independent_tail(plan, i)], [3, 4])
        forged = replace(regular, request={**regular.request, "to": routing.SHARD})
        altered = replace(plan, steps=(*plan.steps[:4], forged, final))
        self.assertFalse(run.independent_tail(altered, 3))
        self.assertFalse(run.independent_tail(altered, 4))
        with self.assertRaisesRegex(ValueError, "two-shard"):
            contract.validate([altered], contract.rulebook())

    def test_version_lists_are_required_independently_of_strict_command_replies(self):
        plan = cases.catalog(sources.rows("commands"), sources.rows("stable"), sources.rows("declarations"), "router")
        pattern = plan.steps[0].expect
        entries = pattern.fields["commands"].fields
        self.assertEqual(len(entries), 158)
        commands = {k: {"apiVersions": v.fields["apiVersions"], "deprecatedApiVersions": []}
                    for k, v in entries.items() if not isinstance(v, IfPresent)}
        self.assertEqual(commands["movePrimary"]["apiVersions"], [])
        self.assertEqual(commands["find"]["apiVersions"], ["1"])
        self.assertEqual(entries["bulkWrite"].pattern.fields["apiVersions"], ["1"])
        check(pattern, {"ok": 1, "commands": commands}, {})
        for name, data in (("movePrimary", {"apiVersions": ["1"]}), ("moveChunk", {}),
                           ("find", {"deprecatedApiVersions": ["1"]}), ("serverStatus", {"apiVersions": ["1"]}),
                           ("bulkWrite", {"apiVersions": []}), ("delete", {"deprecatedApiVersions": ["2"]})):
            item = {**commands.get(name, {"deprecatedApiVersions": []}), **data}
            changed = {**commands, name: item}
            if not data:
                del changed[name]
            with self.assertRaises(Violation):
                check(pattern, {"ok": 1, "commands": changed}, {})
