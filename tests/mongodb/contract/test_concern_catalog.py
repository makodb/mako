from dataclasses import replace
import socket
import unittest

import contract
import driver
import loss
import sources
from test_wire import response
import wire
from mongo80 import concern_catalog as catalog
from mongo80 import concern_errors as model
from mongo80.terms import Violation, check


def write(plan):
    step, = (s for s in plan.steps if model.INJECT in s.rules)
    return step


class CatalogWriteConcern(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        plans = {p.name: p for p in contract.concern_error_cases()}
        cls.by_method = {r["operation"]: plans[catalog.compile_program(r).name]
                         for r in sources.rows("concern_catalog")}

    def test_rename_changes_storage_and_preserves_the_local_handle(self):
        plan = self.by_method["rename"]
        move = write(plan)
        self.assertEqual(move.expect.fields["name"], move.request["collection"])
        event, = move.expect.fields["events"]
        self.assertEqual(event["database"], "admin")
        self.assertEqual(event["command"].fields["to"], "contract." + move.request["newName"])
        self.assertEqual([s.expect.fields["exists"] for s in plan.steps[-2:]], [False, True])
        with self.assertRaises(Violation):
            check(move.expect.fields["name"], move.request["newName"], {})

    def test_only_the_third_create_receives_a_write_concern_error(self):
        plan = self.by_method["createCollection"]
        index, call, skip = driver.concern_position(plan)
        self.assertEqual((index, call.command, skip), (3, "create", 2))
        with socket.socket() as listener:
            listener.settimeout(3)
            listener.bind(("127.0.0.1", 0))
            listener.listen()
            with loss.discard_first(listener.getsockname()[1], call.command, concern=model.ERROR, skip=skip) as relay:
                with wire.connect(relay.server_address[1]) as client, listener.accept()[0] as upstream:
                    upstream.settimeout(3)
                    for i, name in enumerate(("create", "create", "drop", "create", "create")):
                        message = wire.frame(i, {name: "private"})
                        client.sendall(message)
                        self.assertEqual(loss.frame(upstream), message)
                        upstream.sendall(response({"ok": 1}, response_to=i))
                        reply = wire.reply(loss.frame(client), i)
                        self.assertEqual(reply.get("writeConcernError"), model.ERROR if i == index else None)
            self.assertEqual(relay.discarded, {"ok": 1})

    def test_database_drop_is_isolated_from_the_control_collection(self):
        plan = self.by_method["dropDatabase"]
        drop = write(plan)
        self.assertEqual(drop.request["database"], catalog.DISPOSABLE)
        before, after = plan.steps[-2:]
        self.assertEqual([before.request["database"], after.request["database"]], [catalog.DISPOSABLE, "contract"])
        self.assertEqual([before.expect.fields["exists"], after.expect.fields["exists"]], [False, True])
        request = {**drop.request, "database": "contract"}
        bad = replace(plan, steps=tuple(replace(s, request=request) if s is drop else s for s in plan.steps))
        with self.assertRaisesRegex(ValueError, "invalid write concern error program"):
            contract.validate([bad], contract.rulebook(), "client")
        with self.assertRaisesRegex(ValueError, "invalid write concern error schedule"):
            driver.observe(None, 1, bad)

    def test_index_changes_survive_concern_errors(self):
        created = self.by_method["createIndex"]
        reply = write(created).expect.fields["reply"]
        self.assertEqual(reply.fields["writeConcernError"], model.ERROR)
        self.assertEqual(reply.fields["numIndexesAfter"].value, 2)
        for name, selector in (("dropIndex", "x_1"), ("dropIndexes", "*")):
            plan = self.by_method[name]
            self.assertEqual(write(plan).request["index"], selector)
            self.assertEqual(catalog.WILDCARD in write(plan).rules, selector == "*")
            self.assertEqual(plan.steps[-1].command, "listIndexes")
            remaining, = plan.steps[-1].expect.fields["rows"].members
            self.assertEqual(remaining.fields["name"], "_id_")

    def test_every_fault_has_a_catalog_read_after_it(self):
        self.assertEqual(len(self.by_method), 7)
        for plan in self.by_method.values():
            step = write(plan)
            self.assertIs(step.expect.fields["success"], False)
            self.assertEqual(step.expect.fields["error"].fields["code"], 79)
            self.assertNotEqual(step, plan.steps[-1])
            self.assertIn(plan.steps[-1].command, ("listCollections", "listIndexes"))
