from contextlib import contextmanager, nullcontext
from dataclasses import replace
from pathlib import Path
import signal
import socket
import tempfile
import unittest
from unittest.mock import Mock, patch

import contract
import driver
from mongo80 import owners, replica, routing
from mongo80.terms import Long, Unsupported, Violation, check, resolve
import run
import targets
import wire


class OwnerTests(unittest.TestCase):
    config, router, data = 21301, 21302, 21303
    env = {"member": "localhost:21301", "configConnection": "specRS/localhost:21301",
           "dataMember": "localhost:21303", "dataConnection": "dataRS/localhost:21303"}

    def test_repeated_assignment_is_stable_and_reassignment_preserves_the_first_choice(self):
        for initial, other in ((owners.SHARD, routing.SHARD), (routing.SHARD, owners.SHARD)):
            first = owners.assignment("route_a", initial)
            self.assertEqual(first, owners.assignment("route_a", initial, initial))
            held, rejected = owners.assignment("route_a", other, initial)
            self.assertEqual(held, initial)
            with self.assertRaises(Violation):
                check(rejected.expect, {"ok": 1}, {})
            cursor = {"ns": "config.databases", "id": Long(0),
                      "firstBatch": [{"_id": "route_a", "primary": other}]}
            with self.assertRaises(Violation):
                check(owners.primary_row("route_a", held).expect, {"ok": 1, "cursor": cursor}, {})
        for db, owner in (("admin", owners.SHARD), ("route_a", "foreign"), ("route_db.a", "config")):
            with self.assertRaises(Unsupported):
                owners.assignment(db, owner)

    def test_residency_is_independent_of_a_successful_router_read(self):
        plan = owners.placement()
        reads = [s for s in plan.steps if "owners.resident" in s.rules]
        self.assertEqual(len(reads), 12)
        for east, config in zip(reads[::2], reads[1::2], strict=True):
            self.assertIs(type(east), owners.DataStep)
            self.assertTrue(config.on_member)
            self.assertEqual(east.request, config.request)
            db = east.request["$db"]
            role = db.split("_")[-1]
            selected, other = (east, config) if role == owners.SHARD else (config, east)
            rows = selected.expect.fields["cursor"].fields["firstBatch"]
            blank = {"ok": 1, "cursor": {"id": Long(0), "ns": db + ".items", "firstBatch": []}}
            copy = {"ok": 1, "cursor": {**blank["cursor"], "firstBatch": rows}}
            check(selected.expect, copy, {})
            check(other.expect, blank, {})
            with self.assertRaises(Violation):
                check(selected.expect, blank, {})
            with self.assertRaises(Violation):
                check(other.expect, copy, {})
            self.assertTrue(all(row["label"] == role for row in rows))
            if len(rows) == 6:
                self.assertEqual([row["_id"] for row in rows], [1, 2, 3, 4, 5, 7])
                self.assertEqual(rows[2]["v"], 37)
        final = [s for s in reads if len(s.expect.fields["cursor"].fields["firstBatch"]) == 6]
        self.assertEqual(len(final), 2)

    def test_c_placement_uses_the_selected_database_including_refreshes(self):
        first, *ops = owners.placed_client().steps
        self.assertEqual(first.request["database"], "admin")
        db = first.request["command"]["enableSharding"]
        events = [e for s in ops for e in s.expect.fields["events"]]
        self.assertEqual([e["name"] for e in events],
                         ["insert", "find", "getMore", "getMore", "update", "delete", "aggregate", "find"])
        self.assertTrue(all(s.request["database"] == db for s in ops))
        self.assertTrue(all(e["database"] == db for e in events))
        self.assertEqual([row["_id"] for row in ops[-1].expect.fields["rows"]], [7, 5, 4, 3, 2, 1])

    def test_primary_changes_are_serial_and_empty_shard_removal_stays_isolated(self):
        groups = list(run.deployments(run.selected("owner-changes", None)))
        self.assertEqual(len(groups), 6)
        for profile, (setup, plan) in groups:
            self.assertEqual((profile, setup), (replica.SHARDS, owners.bootstrap()))
            if "movePrimary" in [s.command for s in plan.steps]:
                change, = (i for i, s in enumerate(plan.steps) if s.command == "movePrimary")
                self.assertTrue(all(s.command != "insert" for s in plan.steps[:change]))
                self.assertTrue(any(s.command == "insert" for s in plan.steps[change+1:]))
        for paused in (False, True):
            plan = owners.drain(paused=paused)
            remove = [s for s in plan.steps if s.command == "removeShard"]
            self.assertEqual([s.expect.fields["state"] for s in remove], ["started", "ongoing", "completed"])
            self.assertIsNone(remove[0].pending)
            self.assertIsNone(remove[1].pending)
            self.assertEqual(remove[2].pending, owners.ongoing())
            if paused:
                for removal in remove[:2]:
                    prior = plan.steps[plan.steps.index(removal)-1]
                    self.assertEqual(prior.command, "balancerStatus")
                    self.assertEqual(prior.expect.fields["mode"], "off")
                self.assertIn("owners.wait_balancer", remove[1].rules)
            else:
                self.assertIn("owners.wait_primary", remove[1].rules)
                state = plan.steps[plan.steps.index(remove[1]) - 1]
                self.assertEqual(state.expect.fields["mode"], "off")
            bad = replace(plan, steps=(*plan.steps[:2], *plan.steps[3:]))
            with self.assertRaisesRegex(ValueError, "two-shard"):
                contract.validate([bad], contract.rulebook())

    def test_no_premature_completion_or_unknown_remaining_work(self):
        db = "route_only_primary"
        counts = {"chunks": 0, "dbs": 1, "jumboChunks": 0, "collectionsToMove": 0}
        pending = {"ok": 1, "state": "ongoing", "remaining": counts, "dbsToMove": [db]}
        done = {"ok": 1, "state": "completed", "shard": owners.SHARD}
        check(owners.ongoing(db), pending, {})
        for bad in (done, {**pending, "dbsToMove": []}, {**pending, "remaining": {**counts, "dbs": 0}},
                    {**pending, "remaining": {**counts, "chunks": 1}}, {**pending, "collectionsToMove": ["d.c"]}):
            with self.assertRaises(Violation):
                check(owners.ongoing(db), bad, {})
        finish, = (s for s in owners.drain().steps if s.pending)
        with patch.object(wire, "observe", return_value=pending) as observe:
            with self.assertRaises(Violation):
                wire.exchange(None, 9, finish, {})
            observe.assert_called_once()
        empty = {**pending, "dbsToMove": [], "remaining": {**counts, "dbs": 0}}
        with patch.object(wire, "observe", side_effect=[empty, done]) as observe, patch("wire.time.sleep"):
            wire.exchange(None, 9, finish, {})
            self.assertEqual(observe.call_count, 2)

    def test_registration_requires_two_bound_primaries_and_a_clean_negative_transition(self):
        steps = owners.bootstrap().steps
        self.assertEqual(steps[:8], routing.bootstrap().steps)
        start, ready, config, before, old, one, again, add, two, after = steps[8:]
        spec = resolve(start.request, self.env)["replSetInitiate"]
        self.assertEqual(spec, {"_id": owners.SET, "members": [{"_id": 0, "host": self.env["dataMember"]}]})
        self.assertNotEqual(spec["_id"], replica.SET_NAME)
        self.assertIsNotNone(ready.pending)
        check(config.expect, {"ok": 1, "config": {**spec, "version": 1}}, dict(self.env))
        with self.assertRaisesRegex(Violation, "version missing"):
            check(config.expect, {"ok": 1, "config": spec}, dict(self.env))
        check(before.expect, {"ok": 1, "enabled": False}, dict(self.env))
        self.assertEqual(again, before)
        self.assertEqual(old.request, {**add.request, "maxSize": 32})
        self.assertEqual(resolve(add.request, self.env), {"addShard": self.env["dataConnection"],
                                                         "name": owners.SHARD, "$db": "admin"})
        self.assertEqual(one, routing.listing())
        self.assertEqual(two, owners.listing())
        with self.assertRaises(Violation):
            check(old.expect, {"ok": 0, "code": 14, "errmsg": "wrong type"}, {})
        with self.assertRaises(Violation):
            check(after.expect, {"ok": 1, "enabled": True, "shardName": "config",
                                 "configServer": self.env["configConnection"]}, dict(self.env))

    def test_unordered_membership_checks_bijection_roles_and_catalog_exhaustion(self):
        cfg = {"_id": "config", "host": self.env["configConnection"], "state": 1}
        shard = {"_id": owners.SHARD, "host": self.env["dataConnection"], "state": Long(1)}
        for rows in ([cfg, shard], [shard, cfg]):
            check(owners.listing().expect, {"ok": 1, "shards": rows}, dict(self.env))
        for rows in ([cfg], [shard, shard], [cfg, shard, cfg], [cfg, {**shard, "state": 0}],
                     [cfg, {**shard, "maxSize": 0}],
                     [{**cfg, "host": shard["host"]}, {**shard, "host": cfg["host"]}]):
            with self.assertRaises(Violation):
                check(owners.listing().expect, {"ok": 1, "shards": rows}, dict(self.env))
        cursor = {"ns": "config.shards", "id": Long(0), "firstBatch": [cfg, shard]}
        pattern = owners.metadata().steps[0].expect
        check(pattern, {"ok": 1, "cursor": cursor}, dict(self.env))
        with self.assertRaises(Violation):
            check(pattern, {"ok": 1, "cursor": {**cursor, "id": Long(7)}}, dict(self.env))

    def test_only_the_named_topology_and_registered_schedule_can_address_a_data_member(self):
        plan = owners.bootstrap()
        rules = contract.rulebook()
        changed = replace(plan.steps[-3], request={"addShard": "other/localhost:1", "$db": "admin"})
        with self.assertRaisesRegex(ValueError, "invalid two-shard"):
            contract.validate([replace(plan, steps=(*plan.steps[:-3], changed, *plan.steps[-2:]))], rules)
        with self.assertRaisesRegex(ValueError, "requires a two-shard"):
            contract.validate([replace(owners.metadata(), profile=replica.ROUTER)], rules)
        with self.assertRaisesRegex(ValueError, "two-shard bootstrap"):
            list(run.deployments([owners.metadata()]))
        selected = run.selected("owners", owners.client().name)
        self.assertEqual(selected[0], plan)
        self.assertIn("directConnection=false", driver.connection_string(self.router, selected[1], None))

    def test_restart_preserves_bindings_but_never_rebuilds_catalog_or_data(self):
        plan = owners.recovery()
        groups = [batch for _, batch in run.deployments(run.selected("owners", None))]
        self.assertEqual(groups[-1], [owners.bootstrap(), plan])
        self.assertNotIn(plan, groups[0])
        boundary, = [i for i, s in enumerate(plan.steps) if s.reopen_before]
        flush, second = plan.steps[boundary-2:boundary]
        self.assertIs(type(flush), owners.DataStep)
        self.assertTrue(second.on_member)
        self.assertEqual([flush.command, second.command], ["fsync", "fsync"])
        for index in (boundary-2, boundary-1):
            bad = replace(plan, steps=(*plan.steps[:index], *plan.steps[index+1:]))
            with self.assertRaisesRegex(ValueError, "two-shard"):
                contract.validate([bad], contract.rulebook())
        post = plan.steps[boundary:]
        self.assertTrue(post[0].on_member)
        self.assertIs(type(post[1]), owners.DataStep)
        self.assertTrue(all(s.pending for s in post[:2]))
        self.assertFalse(any(s.command in ("replSetInitiate", "addShard", "enableSharding") for s in post))
        self.assertTrue(all("owners.restart" in s.rules for s in post[:-4]))
        self.assertTrue(all("owners.resume" in s.rules for s in post[-4:]))
        deployment = Mock(profile=replica.SHARDS, port=self.config, router_port=self.router, data_port=self.data)
        with patch.object(wire, "connect", side_effect=nullcontext), patch.object(wire, "exchange") as exchange:
            run.execute("durable", [plan], deployment, run.empty_counts(), None)
        deployment.reopen.assert_called_once_with()
        self.assertEqual(exchange.call_args_list[boundary].args[3], self.env)

    def test_data_port_remains_reserved_while_the_config_member_starts(self):
        @contextmanager
        def server(target, binary, data, profile, port, *, peer_port, data_member=False, api_fixture=False):
            self.assertIs(api_fixture, False)
            with socket.socket() as probe:
                if not data_member:
                    with self.assertRaises(OSError):
                        probe.bind(("127.0.0.1", peer_port))
                    probe.bind(("127.0.0.1", targets.available_port()))
                else:
                    probe.bind(("127.0.0.1", port))
                yield targets.Endpoint(Mock(), probe.getsockname()[1])

        with tempfile.TemporaryDirectory() as tmp, patch.object(targets, "server", server):
            with targets.Deployment("memory", Path("member"), Path(tmp), replica.SHARDS) as deployment:
                self.assertNotEqual(deployment.port, deployment.data_port)

    def test_interruption_stops_both_processes_and_retains_each_data_path_and_port(self):
        deployment = targets.Deployment("mongodb", Path("mongod"), Path("temp"), replica.SHARDS)
        deployment.endpoint = targets.Endpoint(Mock(), self.config, router_port=self.router)
        deployment.shard = targets.Endpoint(Mock(), self.data)
        deployment.router_stack = Mock()
        first, second = deployment.endpoint, deployment.shard
        events = []
        for member in (first, second):
            member.proc.kill.side_effect = lambda p=member.port: events.append(p)
            member.proc.wait.side_effect = lambda timeout: events.append("wait") or -signal.SIGKILL
        with patch.object(targets, "server", side_effect=[nullcontext(targets.Endpoint(Mock(), self.config)),
                                                        nullcontext(targets.Endpoint(Mock(), self.data))]) as start, \
                patch.object(Path, "mkdir"):
            deployment.reopen()
        deployment.router_stack.close.assert_called_once_with()
        self.assertEqual(events, [self.config, self.data, "wait", "wait"])
        self.assertTrue(first.interrupted and second.interrupted)
        self.assertEqual([(c.args[2].name, c.args[4], c.kwargs["peer_port"]) for c in start.call_args_list],
                         [("config", self.config, self.data), ("shard", self.data, self.config)])
        deployment.stack.close()

    def test_per_process_dispatch_and_failure_blocks_every_dependent_case(self):
        deployment = Mock(profile=replica.SHARDS, port=self.config, router_port=self.router, data_port=self.data)
        plan = owners.bootstrap()
        report = run.empty_counts()
        with patch.object(wire, "connect", side_effect=nullcontext), patch.object(wire, "exchange") as exchange:
            run.execute("memory", [plan], deployment, report, None)
        self.assertEqual([c.args[0] for c in exchange.call_args_list], [self.config] * 4 + [self.router] * 4
                         + [self.data] * 4 + [self.router, self.router, self.data, self.router, self.router, self.data])
        self.assertEqual(exchange.call_args.args[3], self.env)
        with patch.object(wire, "connect"), patch.object(wire, "exchange", side_effect=[None] * 8 +
                  [Violation("member")]), patch("builtins.print"):
            run.execute("memory", [plan, owners.metadata(), owners.client()], deployment, report, None)
        self.assertEqual(report["blocked"], [owners.metadata().name, owners.client().name])

    def test_private_directories_and_cleanup_even_if_second_server_cannot_start(self):
        closed = []

        @contextmanager
        def server(target, binary, data, profile, port, *, peer_port, data_member=False, api_fixture=False):
            self.assertIs(api_fixture, False)
            self.assertEqual(profile, replica.SHARDS)
            if data_member:
                self.assertEqual((data.name, port, peer_port), ("shard", self.data, self.config))
                raise RuntimeError("data member did not start")
            self.assertEqual((data.name, port, peer_port), ("config", None, self.data))
            try:
                yield targets.Endpoint(Mock(), self.config, router_port=self.router)
            finally:
                closed.append(self.config)

        with tempfile.TemporaryDirectory() as tmp, patch.object(targets, "server", server), patch.object(
                targets, "reserved_port", return_value=nullcontext(self.data)):
            with self.assertRaises(targets.StartupError):
                with targets.Deployment("memory", Path("member"), Path(tmp), replica.SHARDS):
                    self.fail("incomplete setup")
        self.assertEqual(closed, [self.config])
