from contextlib import ExitStack
from dataclasses import replace
import socket
import struct
import unittest

import bsoncodec
import contract
from mongo80 import partition_source as model, replica, voters
from mongo80.terms import Long, Violation, check
import partition_links as links
import reference_report
import run
import voter_target
import wire


class PartitionTests(unittest.TestCase):
    def test_owned_group_and_unchanged_schedule(self):
        plan, = group = run.selected(model.SUITE, model.NAME)
        self.assertEqual(plan, model.history())
        self.assertEqual(list(run.deployments(group)), [(replica.VOTERS, group)])
        self.assertNotIn(plan, contract.compile_plans("all"))
        for target in ("memory", "durable"):
            self.assertRaises(ValueError, voter_target.deployment, target, None, None, group)
        self.assertRaises(ValueError, voter_target.partition_selection, [voters.bootstrap(), plan])
        i, sample = next((i, s) for i, s in enumerate(plan.steps) if s.member_event == "release")
        self.assertEqual(sample.via, "right")
        self.assertEqual(sample.wait_seconds, model.AFTER_SECONDS)
        self.assertEqual(sample.before[0].request["mode"], "off")
        self.assertEqual([i + 1], [n for n in range(1, len(plan.steps)) if run.independent_tail(plan, n)])
        for bad in (replace(sample, via="primary"), replace(sample, wait_seconds=0), replace(sample, before=())):
            changed = replace(plan, steps=(*plan.steps[:i], bad, *plan.steps[i + 1:]))
            self.assertRaises(ValueError, voter_target.partition_selection, [changed])
            with self.assertRaisesRegex(ValueError, "invalid three-voter schedule"):
                contract.validate([changed], contract.rulebook())
            self.assertFalse(run.independent_tail(changed, i + 1))

    def test_only_receiver_can_chain_without_a_hint(self):
        forced, automatic = plans = run.selected(model.SUITE, None)
        self.assertEqual(list(run.deployments(plans)),
                         [(replica.VOTERS, [forced]), (replica.VOTERS, [automatic])])
        self.assertEqual([automatic], run.selected(model.SUITE, model.AUTOMATIC))
        for invalid in (plans[::-1], [automatic] * 2, [forced, voters.bootstrap()]):
            self.assertRaises(ValueError, voter_target.partition_selection, invalid)
        self.assertRaises(ValueError, voter_target.deployment, "mongodb", None, None, plans)
        steps = list(automatic.steps)
        self.assertNotIn("replSetSyncFrom", [s.command for s in steps])
        self.assertEqual([s.member_event for s in steps if isinstance(s, model.Isolated)],
                         ["disconnect", "restore"])
        update, reset = [s for s in steps if s.command == "setParameter"]
        option = model.sync_chaining.OVERRIDE
        self.assertEqual([(s.via, s.request[option]) for s in (update, reset)], [("right", True), ("right", False)])
        for s in steps[steps.index(update) + 1:steps.index(reset)]:
            if s.command == "getParameter" and option in s.request:
                self.assertRaises(Violation, check, s.expect, {"ok": 1, option: s.via != "right"}, {})
        transition, = [s for s in steps if "split.automatic" in s.rules]
        write, = [s for s in steps if "split.all" in s.rules]
        self.assertLess(steps.index(transition), steps.index(write))
        self.assertLess(steps.index(write), steps.index(reset))
        self.assertEqual(write.request["writeConcern"]["w"], 3)
        self.assertRaises(Violation, check, write.expect, {"ok": 1, "n": 1, "writeConcernError": {"code": 64}}, {})
        for before, after in ((update, replace(update, via="left")),
                              (transition, model.sync_chaining.select("right", "left", "split.force")),
                              (write, replace(write, request={**write.request, "writeConcern": {"w": 2}}))):
            changed = replace(automatic, steps=tuple(after if s is before else s for s in steps))
            self.assertRaises(ValueError, voter_target.partition_selection, [changed])
            with self.assertRaisesRegex(ValueError, "invalid three-voter schedule"):
                contract.validate([changed], contract.rulebook())

    def test_no_shared_partition_receipt(self):
        observed = [(p.name, i, s) for p in model.histories() for i, s in enumerate(p.steps, 1)
                    if s.member_event == "restore"]
        forced = {"history": model.NAME, "fromPrimary": 2, "toPrimary": 3, "samples": 6,
                  "spanNS": 10**10, "afterReleaseNS": 10**10}
        automatic = {"history": model.AUTOMATIC, "fromPrimary": 4, "toPrimary": 1}
        verify = reference_report.partition_window
        self.assertEqual(verify([forced, automatic], observed), [forced, automatic])
        self.assertEqual(verify([automatic], observed[1:]), [automatic])
        for wrong in (forced, dict(automatic, toPrimary=False), dict(automatic, fromPrimary=0),
                      dict(automatic, samples=1), dict(automatic, history=model.NAME)):
            self.assertRaises(ValueError, verify, [forced, wrong], observed)
        self.assertRaises(ValueError, verify, [automatic, forced], observed)
        self.assertRaises(ValueError, verify, [automatic] * 2, observed[1:] * 2)

    def test_same_sample_has_two_independent_predictions(self):
        check_step, = [s for s in model.history().steps if s.member_event == "release"]
        self.assertIsNone(check_step.pending)
        for count in range(1, 5):
            actual = {"ok": 1, "cursor": {"ns": voters.DB + "." + model.COLL,
                       "id": Long(0), "firstBatch": list(model.ROWS[:count])}}
            for n, expect in ((3, check_step.expect), (1, check_step.review.expect)):
                if count == n:
                    check(expect, actual, {})
                else:
                    self.assertRaises(Violation, check, expect, actual, {})

    def test_two_sided_health_without_losing_the_middle_member(self):
        hosts = ("localhost:10011", "localhost:10012", "localhost:10013")
        env = voters.bindings(hosts, dict(zip(voters.ROLES, range(3))))
        for n, via in ((0, "primary"), (2, "right")):
            step = model.contact(via, False)
            rows = [{"_id": i, "name": label, "health": 1.0, "state": 1 if i == 0 else 2}
                    for i, label in enumerate(hosts)]
            rows[n].update(self=True, stateStr="SECONDARY" if n else "PRIMARY")
            reply = {"ok": 1, "myState": rows[n]["state"], "set": voters.NAME, "members": rows}
            check(step.pending, reply, env)
            self.assertRaises(Violation, check, step.expect, reply, env)
            rows[2 - n].update(state=8, health=0.0)
            check(step.expect, reply, env)
            for idx, fields in ((1, {"health": 0}), (2 - n, {"state": 1}), (1, {"self": True})):
                prior = dict(rows[idx])
                rows[idx].update(fields)
                self.assertRaises(Violation, check, step.expect, reply, env)
                rows[idx] = prior

    def test_greeting_is_an_identifier_only(self):
        body = {"isMaster": 1, "hostInfo": "local:23132"}
        data = struct.pack("<I", 0) + b"admin.$cmd\0" + struct.pack("<ii", 0, -1) + bsoncodec.encode(body)
        self.assertEqual(links.advertised_port(struct.pack("<iiii", len(data) + 16, 1, 0, 2004) + data), 23132)
        self.assertEqual(links.advertised_port(wire.frame(1, body)), 23132)
        frame = wire.frame(1, body, flags=1)
        self.assertEqual(links.advertised_port(frame), 23132)
        self.assertRaises(Violation, links.advertised_port, frame[:-1] + bytes([frame[-1] ^ 1]))
        self.assertIsNone(links.advertised_port(wire.frame(1, {"_isSelf": 1, "$db": "admin"}, flags=1)))
        self.assertRaises(Violation, links.advertised_port, wire.frame(1, {"_isSelf": 1, **body}))
        for wrong in ({"hello": 1}, {"find": "other", **body}, dict(body, hostInfo=10001),
                      dict(body, hostInfo="name:-1"), dict(body, hostInfo=":1234")):
            self.assertRaises(Violation, links.advertised_port, wire.frame(1, wrong))

    def test_closed_pair_and_live_third_node(self):
        with ExitStack() as stack:
            servers = [stack.enter_context(socket.socket()) for _ in range(3)]
            for listener in servers:
                listener.bind(("127.0.0.1", 0))
                listener.listen()
                listener.settimeout(3)
            ports = tuple(s.getsockname()[1] for s in servers)
            net = stack.enter_context(links.Links(ports))
            self.assertRaises(Violation, net.disconnect)
            self.assertRaises(Violation, net.register, None, 1, 0)

            def dial(src, dst, blocked=False):
                incoming = stack.enter_context(wire.connect(int(net.addresses[dst].split(":")[1])))
                incoming.settimeout(3)
                first = wire.frame(1, {"hello": 1, "hostInfo": "local:" + str(ports[src])})
                incoming.sendall(first)
                if blocked:
                    self.assertEqual(incoming.recv(1), b"")
                    return
                peer = stack.enter_context(servers[dst].accept()[0])
                peer.settimeout(3)
                self.assertEqual(wire.read_exact(peer, len(first)), first)
                return incoming, peer

            a, _ = dial(0, 2)
            b, _ = dial(2, 0)
            c, d = dial(1, 2)
            startup = stack.enter_context(wire.connect(int(net.addresses[0].split(":")[1])))
            startup.settimeout(3)
            startup.sendall(wire.frame(1, {"_isSelf": 1}, flags=1))
            stack.enter_context(servers[0].accept()[0])
            net.disconnect()
            self.assertRaises(Violation, net.register, None, None, 0)
            for channel in (a, b, startup):
                self.assertEqual(channel.recv(1), b"")
            dial(0, 2, True)
            self.assertRaises(Violation, net.restore)
            dial(2, 0, True)
            d.sendall(b"x")
            self.assertEqual(c.recv(1), b"x")
            self.assertEqual(net.restore(), (1, 1))
            dial(0, 2)
            net.verify()

    def test_reconciliation_rejects_short_or_one_sided_intervals(self):
        restore, = [s for s in model.history().steps if s.member_event == "restore"]
        observed = [(model.NAME, 1, restore)]
        row = {"history": model.NAME, "samples": 6, "spanNS": 10**10, "afterReleaseNS": 10**10,
               "fromPrimary": 1, "toPrimary": 2}
        verify = reference_report.partition_window
        self.assertEqual(verify([row], observed), [row])
        for changes in ({"fromPrimary": 0}, {"toPrimary": True}, {"afterReleaseNS": 10**10 - 1},
                        {"spanNS": 10**10 - 1}, {"samples": 5}, {"endpoint": "unwanted"}):
            self.assertRaises(ValueError, verify, [{**row, **changes}], observed)
        self.assertRaises(ValueError, verify, [row], [])
        self.assertRaises(ValueError, verify, [], observed)
