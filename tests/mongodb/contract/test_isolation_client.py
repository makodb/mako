from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import driver
import run
import voter_target
from mongo80 import isolation_client as model, primary_catchup, read_isolation, replica, voters
from mongo80.terms import Binary, Long, Timestamp, Unsupported, Violation, check


class CausalReplication(unittest.TestCase):
    def setUp(self):
        self.a, self.b = model.histories()

    def test_replication_controls_are_part_of_private_applications(self):
        group = [voters.bootstrap(), self.a, self.b]
        self.assertEqual(list(run.deployments(group)), [(replica.VOTERS, [group[0], client])
                                                       for client in group[1:]])
        for client in group[1:]:
            self.assertTrue(voter_target.chaining_selection([group[0], client]))
            stop, resume = (s for s in client.steps if isinstance(s, model.Controlled))
            self.assertEqual(stop.before, primary_catchup.pause("left") + primary_catchup.pause("right"))
            self.assertEqual(resume.before, tuple(primary_catchup.resume(role) for role in voters.ROLES[1:]))
            self.assertEqual(stop.request["opts"]["writeConcern"]["w"], 1)
            self.assertTrue(stop.request["useSession"])
            self.assertTrue(stop.request["observeTimes"])
            with self.assertRaises(ValueError):
                driver.invoke(None, (1, 2, 3), client)
            single = replace(stop, before=stop.before[:2])
            forged = replace(client, steps=tuple(single if s is stop else s for s in client.steps))
            with self.assertRaises(ValueError):
                driver.live_isolation(None, (1, 2, 3), forged)
            with self.assertRaises(ValueError):
                voter_target.chaining_selection([group[0], forged])
        with self.assertRaises(Unsupported):
            model.Reader(None)

    def test_insert_options_have_separate_input_and_command_widths(self):
        for program in (self.a, self.b):
            for step in (s for s in program.steps if s.command == "insert"):
                original = step.request["opts"]["writeConcern"]
                self.assertIs(type(original["wtimeout"]), int)
                cmd = step.expect.fields["events"][0]["command"]
                concern = cmd.fields["writeConcern"]
                check(concern, {"w": original["w"], "wtimeout": Long(15000)}, {})
                for wrong in (original, {"w": Long(original["w"]), "wtimeout": Long(15000)},
                              {"w": original["w"], "wtimeout": Long(14999)}):
                    with self.assertRaises(Violation):
                        check(concern, wrong, {})

    def test_uses_only_the_three_private_voter_endpoints(self):
        with patch.object(driver, "_live_calls") as observe:
            driver.live_isolation(None, (27020, 27021, 27022), self.a)
        _, uri, plan, encode = observe.call_args.args
        self.assertEqual(plan, self.a)
        self.assertIn("localhost:27020,localhost:27021,localhost:27022", uri)
        self.assertIn("replicaSet=" + replica.SET_NAME, uri)
        self.assertIn("retryReads=false", uri)
        self.assertIn("retryWrites=false", uri)
        self.assertTrue(all(isinstance(encode(i), bytes) for i in range(len(plan.steps))))

    def test_command_time_tracks_the_last_session_sample_and_level(self):
        for client in (self.a, self.b):
            active = None
            current = 0
            binding = {}
            for step in client.steps:
                if "client.session_id" in step.rules:
                    active = step.expect.fields["lsid"]["id"].name
                    binding[active] = Binary(bytes(range(16)), 4)
                if model.SESSION in step.rules:
                    current += 1
                    stamp = step.expect.fields["operationTime"]
                    if current == 1:
                        binding[stamp.name] = Timestamp(current)
                    else:
                        with self.assertRaises(Violation):
                            check(stamp, Timestamp(current - 2), dict(binding))
                    check(stamp, Timestamp(current), binding)
                if step.command not in ("find", "aggregate") or "client.find" in step.rules:
                    continue
                cmd = step.expect.fields["events"][0]["command"]
                self.assertEqual(cmd.fields["lsid"]["id"].name, active)
                level = step.request.get("collectionReadConcern")
                causal = "client.causal" in step.rules
                if causal:
                    time = cmd.fields["readConcern"]["afterClusterTime"]
                    self.assertEqual(binding[time.name], Timestamp(current))
                    self.assertEqual("level" in cmd.fields["readConcern"], level is not None)
                elif level:
                    self.assertEqual(cmd.fields["readConcern"], {"level": level})
                else:
                    self.assertIn("readConcern", cmd.absent)
                if level:
                    self.assertEqual(cmd.fields["readConcern"]["level"], level)

    def test_timeout_has_no_rows_and_matches_both_error_surfaces(self):
        blocked = [s for s in self.a.steps if model.WAIT in s.rules]
        self.assertEqual([s.command for s in blocked], ["find", "aggregate"] * 2)
        self.assertFalse(any(model.WAIT in s.rules for s in self.b.steps))
        for step in blocked:
            fields = step.expect.fields
            self.assertEqual(fields["rows"], [])
            self.assertFalse(fields["success"])
            doc = {"ok": 0, "code": 50, "codeName": "MaxTimeMSExpired", "errmsg": "deadline"}
            error = {"domain": "server", "code": 50, "message": "deadline"}
            check(fields["errorReply"], doc, {})
            check(fields["error"], error, {})
            for wrong in ({"code": 64}, {"domain": "stream"}):
                with self.assertRaises(Violation):
                    check(fields["error"], {**error, **wrong}, {})
            for wrong in ({}, {**doc, "code": 64}, {**doc, "cursor": {}}):
                with self.assertRaises(Violation):
                    check(fields["errorReply"], wrong, {})

    def test_complete_prefixes_including_the_secondary_barrier(self):
        for client, expected in ((self.a, [read_isolation.AFTER] * 4),
                                 (self.b, [read_isolation.BEFORE] * 4 + [read_isolation.AFTER] * 2)):
            rows = [s.expect.fields["rows"] for s in client.steps if model.VISIBLE in s.rules]
            self.assertEqual(rows, [*expected, read_isolation.FINAL])
            with self.assertRaises(Violation):
                check(rows[-1], list(reversed(read_isolation.FINAL)), {})
