import struct
import subprocess
import tempfile
import unittest
from dataclasses import replace
from pathlib import Path
from unittest.mock import patch

import bsoncodec
import contract
import driver
import driver_model
from mongo80 import client_batches as model
from mongo80 import client_settings
from mongo80.terms import Unsupported, Violation, check
import wire


def example(name):
    return next(case for case in model.CASES if case.name == name)


def observed(plan, *, count, indices=()):
    item = plan.steps[0]
    result = {"success": not indices, "reply": {"insertedCount": count}, "events": []}
    for event in item.expect.fields["events"]:
        result["events"].append({**event, "command": dict(event["command"].fields)})
    if indices:
        result["reply"]["writeErrors"] = [{"index": i, "code": 11000, "errmsg": "duplicate"} for i in indices]
        result["error"] = {"domain": "server", "code": 11000, "message": "duplicate"}
    return result


class DriverModelTests(unittest.TestCase):
    def test_private_build_links_every_driver_source_and_stops_on_compile_failure(self):
        for failed, encrypted in ((False, False), (True, False), (False, True), (True, True)):
            linked = []

            def compiler(args, *, env, check):
                self.assertTrue(check)
                self.assertIn("-pthread", args)
                if "-c" in args:
                    source = args[args.index("-c") + 1]
                    self.assertIn("-Werror", args)
                    self.assertIn("-I/headers", args)
                    self.assertEqual("-DMONGODB_ENCRYPTION_ADAPTER" in args, encrypted)
                    self.assertNotIn("-lmongoc2", args)
                    if failed and source.name == "driver_cursor.c":
                        raise subprocess.CalledProcessError(1, args)
                    args[args.index("-o") + 1].write_text(source.name)
                else:
                    self.assertIn("-lmongoc2", args)
                    linked.extend(p.read_text() for p in args if isinstance(p, Path) and p.suffix == ".o")

            with (tempfile.TemporaryDirectory() as tmp, patch.object(driver.build_driver, "build"),
                  patch.object(driver.vault_build, "build"),
                  patch.object(driver.subprocess, "check_output", side_effect=["-I/headers", "-lmongoc2"]),
                  patch.object(driver.subprocess, "run", side_effect=compiler)):
                if failed:
                    with self.assertRaises(subprocess.CalledProcessError):
                        driver.compile_adapter(tmp, True, encryption=encrypted)
                    self.assertEqual(linked, [])
                else:
                    binary = driver.vault_build.ADAPTER if encrypted else "driver"
                    self.assertEqual(driver.compile_adapter(tmp, True, encryption=encrypted), Path(tmp) / binary)
                    self.assertCountEqual(linked, [p.name for p in driver.HOME.glob("driver*.c")
                                                   if encrypted or p.name not in (
                                                       "driver_vault.c", "driver_batch.c", "driver_spawn.c",
                                                       "driver_kms.c")])
                    self.assertEqual(linked[0], "driver.c")
                self.assertEqual(list(Path(tmp).iterdir()), [])

    def test_local_profile_excludes_discovery_and_application_commands(self):
        plans = driver_model.local_plans()
        self.assertTrue(all(p in contract.compile_plans("client") for p in plans))
        self.assertIn(client_settings.preferences(), plans)
        self.assertNotIn(client_settings.declaration(), plans)
        with patch("driver_model.driver.invoke") as invoke:
            for plan in (client_settings.declaration(), contract.compile_plans("descriptions")[-1]):
                with self.assertRaisesRegex(ValueError, "registered local"):
                    driver_model.exercise_local(None, plan)
            invoke.assert_not_called()

    def test_local_profile_detects_a_connection_even_if_no_events_were_emitted(self):
        plan = client_settings.optional()
        values = [step.expect.fields for step in plan.steps]
        with (patch("driver.socket.socket") as sock, patch("driver.select.select") as select,
              patch("driver_model.driver.invoke", return_value=values)):
            listener = sock.return_value.__enter__.return_value
            listener.getsockname.return_value = ("127.0.0.1", 4321)
            select.return_value = ([], [], [])
            driver_model.exercise_local(None, plan)
            select.return_value = ([listener], [], [])
            with self.assertRaisesRegex(Violation, "attempted to connect"):
                driver_model.exercise_local(None, plan)
            listener.accept.assert_not_called()

    def test_synthetic_witnesses_are_separate_and_mandatory(self):
        rules = contract.rulebook()
        data = contract.driver_cases(rules)
        self.assertTrue(set(data["rules"]).isdisjoint(
            key for p in contract.compile_plans("all") for step in p.steps for key in step.rules))
        self.assertNotIn("client.split_stop", data["mandatoryReviews"])
        self.assertIn("client.split_stop", data["cases"]["ordered_first"])
        self.assertNotIn("client.split_stop", data["cases"]["ordered_first_261"])
        rules["extra.case"] = {**rules["client.split_count"], "id": "extra.case"}
        with self.assertRaisesRegex(ValueError, "registry disagree"):
            contract.driver_cases(rules)

    def test_compile_inputs_before_contact_and_bound_all_synthetic_profiles(self):
        for case in model.CASES:
            plan, replies = case.compile()
            item, = plan.steps
            self.assertEqual((item.request["api"], item.command, item.rules), (model.API, "insert", case.rules))
            self.assertEqual(len(replies), len(item.expect.fields["events"]))
            self.assertEqual(len(item.request["documents"]), case.count)
            self.assertFalse(plan.retry_writes or plan.retry_reads)
            self.assertTrue(all(0 < len(e["command"].fields["documents"]) <= case.limit
                                for e in item.expect.fields["events"]))
        for change in ({"conflicts": (2, 2)}, {"limit": 0}, {"limit": True}, {"deny_at": 1},
                       {"count": 100_002}, {"count": 100_000}, {"ordered": 1}):
            with self.assertRaises(Unsupported):
                replace(example("exact_multiple"), **change)

    def test_count_and_byte_budget_cut_at_independent_boundaries(self):
        for name, lengths in (("count_100001", [100_000, 1]), ("exact_multiple", [3, 3]),
                              ("one_at_a_time", [1, 1, 1]), ("message_bytes", [2, 2, 1])):
            case = example(name)
            plan, results = case.compile()
            self.assertEqual([r["n"] for r in results], lengths)
            self.assertEqual(plan.steps[0].expect.fields["reply"].fields["insertedCount"].value, sum(lengths))
        doc = plan.steps[0].request["documents"][0]
        self.assertEqual(len(bsoncodec.encode(doc)), 1524)
        self.assertLessEqual(2 * 1524 + 1024, case.hello()["maxMessageSizeBytes"])
        self.assertGreater(3 * 1524, case.hello()["maxMessageSizeBytes"])

    def test_release_offsets_continue_across_failed_ordered_subcommands(self):
        for name, count, indices in (("ordered_first", 5, (1, 7)), ("ordered_middle", 5, (4, 7)),
                                     ("ordered_at_100000", 2, (1,))):
            public, _ = example(name).compile()
            plan, replies = example(name + "_261").compile()
            self.assertEqual(plan.steps[0].request, public.steps[0].request)
            self.assertEqual(sum(r["n"] for r in replies), count)
            actual = observed(plan, count=count, indices=indices)
            check(plan.steps[0].expect, actual, {})
            with self.assertRaises(Violation):
                check(public.steps[0].expect, actual, {})
            with self.assertRaises(Violation):
                check(plan.steps[0].expect, observed(plan, count=count, indices=(0,)), {})

    def test_ordered_error_stops_mid_batch_and_preserves_global_index(self):
        plan, replies = example("ordered_middle").compile()
        self.assertEqual([r["n"] for r in replies], [3, 1])
        self.assertEqual(replies[1]["writeErrors"][0]["index"], 1)
        expected = plan.steps[0].expect
        response = observed(plan, count=4, indices=(4,))
        check(expected, response, {})
        for bad in (observed(plan, count=4, indices=(1,)), observed(plan, count=3, indices=(4,)),
                    {**response, "events": response["events"] * 2}, {**response, "success": True}):
            with self.assertRaises(Violation):
                check(expected, bad, {})

    def test_unordered_indices_cover_multiple_errors_in_one_and_later_batches(self):
        plan, replies = example("unordered_offsets").compile()
        self.assertEqual([[e["index"] for e in r["writeErrors"]] for r in replies], [[1], [0, 2], [1]])
        self.assertEqual([r["n"] for r in replies], [2, 1, 1])
        expected = plan.steps[0].expect
        check(expected, observed(plan, count=4, indices=(1, 3, 5, 7)), {})
        for indices in ((1,), (1, 0, 2, 1), (1, 3, 5, 6)):
            with self.assertRaises(Violation):
                check(expected, observed(plan, count=4, indices=indices), {})

    def test_command_level_failure_is_distinct_from_item_failure(self):
        plan, replies = example("denied_middle").compile()
        self.assertEqual([r["ok"] for r in replies], [1, 0])
        item = plan.steps[0]
        result = observed(plan, count=3)
        result.update(success=False, error={"domain": "server", "code": 13, "message": "denied"})
        with self.assertRaises(Violation):
            check(item.expect, result, {})
        result["reply"]["errorReplies"] = [replies[-1]]
        check(item.expect, result, {})

    def test_transport_checks_section_type_order_count_and_payload(self):
        case = example("exact_multiple")
        plan, _ = case.compile()
        start, finish = plan.steps[0].expect.fields["events"]
        cmd = {**start["command"].fields, "$db": start["database"]}
        limits = case.hello()
        good = wire.frame(125, cmd, "documents")
        driver_model.verify_batch(good, start, limits)
        split = 21 + struct.unpack_from("<i", good, 21)[0]
        driver_model.verify_batch(good[:20] + good[split:] + good[20:split], start, limits)
        for message in (wire.frame(125, cmd), wire.frame(125, cmd, "documents", flags=2),
                        wire.frame(125, {**cmd, "documents": cmd["documents"][:-1]}, "documents"),
                        wire.frame(125, {**cmd, "documents": cmd["documents"][::-1]}, "documents"),
                        wire.frame(125, {**cmd, "ordered": False}, "documents"), good[:-1]):
            with self.assertRaises(Violation):
                driver_model.verify_batch(message, start, limits)
        with self.assertRaises(Violation):
            driver_model.verify_batch(good, finish, limits)
        for key in ("maxMessageSizeBytes", "maxWriteBatchSize", "maxBsonObjectSize"):
            with self.assertRaises(Violation):
                driver_model.verify_batch(good, start, {**limits, key: 1})

    def test_only_response_correlation_depends_on_request_header(self):
        hello = example("message_bytes").hello()
        for request_id in (13, -2):
            request = wire.frame(request_id, {"hello": 1, "$db": "admin"})
            encoded = driver_model.reply(request, 9, hello, greeting=True)
            self.assertEqual(struct.unpack_from("<iiiiiqii", encoded), (len(encoded), 9, request_id, 1, 0, 0, 0, 1))
            self.assertEqual(bsoncodec.decode(encoded[36:]), hello)
            ack = driver_model.reply(request, 10, {"ok": 1.0, "n": 3})
            self.assertEqual(wire.reply(ack, request_id), {"ok": 1.0, "n": 3})
