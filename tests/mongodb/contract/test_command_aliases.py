import unittest
from dataclasses import replace
from unittest.mock import Mock

from mongo80 import command_aliases as aliases
import bsoncodec
import contract
import sources
import wire


class CommandAliases(unittest.TestCase):
    def test_release_aliases_reach_the_wire_without_renaming(self):
        names = {r["alias"]: r["command"] for r in sources.rows("declarations") if r.get("alias")}
        names["shardcollection"] = "shardCollection"
        observed = {}
        for plan in aliases.histories():
            for step in plan.steps:
                if type(step) is not aliases.Alias:
                    continue
                conn = Mock()
                wire.dispatch(conn, 3, step, {})
                raw, = conn.sendall.call_args.args
                self.assertEqual(raw[20], 0)
                body = bsoncodec.decode(raw[21:])
                self.assertEqual(body, step.request)
                name = next(iter(body))
                self.assertNotEqual(name, step.command)
                observed[name] = step.command
        self.assertEqual(observed, names)

    def test_unregistered_shard_schedule_cannot_use_an_alias(self):
        plan = aliases.remove()
        steps = tuple(replace(s, request={**s.request, "removeshard": "other"})
                      if s.command == "removeShard" else s for s in plan.steps)
        with self.assertRaisesRegex(ValueError, "invalid command alias"):
            contract.validate([replace(plan, steps=steps)], contract.rulebook())
