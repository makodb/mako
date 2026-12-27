from dataclasses import replace
import unittest

import contract
import driver
from mongo80 import replica, session_buffer, session_preference as model, stream_members, voters
from mongo80.terms import Bind, Kind, Long, Ref


class CursorPreferences(unittest.TestCase):
    def test_all_direct_and_replica_modes(self):
        plans = list(model.histories())
        self.assertEqual(contract.compile_plans(model.SUITE), plans)
        self.assertEqual(len(plans), 15)
        modes = set()
        for p in plans:
            opened, = (s for s in p.steps if s.request.get("keepCursor"))
            mode = opened.request["cursorPreference"]
            modes.add((p.profile, mode))
            insert, first, final = [s for s in p.steps if s.command]
            self.assertEqual([s.command for s in (insert, first, final)], ["insert", "find", "getMore"])
            find, more = (s.expect.fields["events"][0] for s in (first, final))
            self.assertEqual(find["command"].fields["batchSize"], Long(2))
            self.assertEqual(find["command"].fields["lsid"], {"id": Bind("windowSession", Kind.UUID4)})
            self.assertEqual(more["command"].fields["lsid"], {"id": session_buffer.LSID})
            self.assertEqual(more["command"].fields["getMore"], Ref("cursor"))
            self.assertEqual(more["server"], Ref("selectedServer"))
            if p.profile == replica.VOTERS:
                self.assertEqual(insert.request["opts"]["writeConcern"]["w"], 3)
                if mode.startswith("primary"):
                    self.assertEqual(find["host"], voters.MEMBERS["primary"])
                    self.assertEqual(more["host"], find["host"])
                elif mode.startswith("secondary"):
                    self.assertEqual(find["host"].kind, stream_members.SECONDARY)
            if type(find["host"]) is Bind:
                self.assertEqual(more["host"], Ref(find["host"].name))
        self.assertEqual(modes, {(profile, pref) for profile in model.PROFILES for pref in model.MODES})

    def test_read_mode_cannot_drift(self):
        plan = next(model.histories())
        steps = tuple(replace(s, request={**s.request, "cursorPreference": "primaryPreferred"})
                      if s.request.get("keepCursor") else s for s in plan.steps)
        with self.assertRaisesRegex(ValueError, "unregistered session read preference"):
            driver.connection_string(26331, replace(plan, steps=steps), None)
