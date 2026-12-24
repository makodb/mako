from dataclasses import replace
import socket
import unittest

import contract
import loss
import search_target
import wire
from mongo80 import search_service as search
from mongo80.terms import Binary, Violation, check


class SearchService(unittest.TestCase):
    def setUp(self):
        self.plan = search.create()
        self.call = self.plan.steps[2]
        self.env = {"collection": Binary(bytes(range(16)), 4)}
        self.original = {"createSearchIndexes": search.COLL, "indexes": [{"definition": search.TEXT}]}
        self.doc = {"manageSearchIndex": search.COLL, "userCommand": self.original,
                    "collectionUUID": self.env["collection"], "$db": self.plan.name}

    def test_private_exchange_has_a_fixed_receipt_and_request_identity(self):
        with search_target.listen() as script, socket.create_connection(("127.0.0.1", script.port), 3) as sock:
            with script.exchange(self.call, self.env):
                sock.sendall(wire.frame(25, self.doc, flags=1))
                self.assertEqual(wire.reply(loss.frame(sock), 25), {"ok": 1.0, "indexesCreated": [search.DEFAULT]})
            with self.assertRaisesRegex(Violation, "missing 1"):
                with script.exchange(self.call, self.env):
                    pass

    def test_match_collection_uuid_database_and_ordered_user_models(self):
        for change in ({"collectionUUID": Binary(b"a" * 16, 4)}, {"manageSearchIndex": "wrong"}, {"$db": "wrong"},
                       {"userCommand": {**self.original, "indexes": []}}, {"userCommand": {"updateSearchIndex": "x"}}):
            with self.subTest(change=change), self.assertRaises(Violation):
                script = search_target.Script()
                with script.exchange(self.call, self.env):
                    script.respond({**self.doc, **change})

    def test_complete_definitions_forwarded_for_both_identifiers(self):
        plan = search.definitions()
        updates = [s for s in plan.steps if s.command == "updateSearchIndex"]
        self.assertEqual(len(updates), 4)
        for a, b in zip(updates[::2], updates[1::2], strict=True):
            self.assertIn("name", a.request)
            self.assertIn("id", b.request)
            self.assertEqual(a.request["definition"], b.request["definition"])
        step = updates[-1]
        cmd = {k: v for k, v in step.request.items() if k != "$db"}
        doc = {**self.doc, "$db": plan.name, "userCommand": cmd}
        expected, reply = step.peer[0]
        check(expected, doc, self.env)
        check(step.expect, reply, self.env)
        for key in ("analyzer", "searchAnalyzer", "mappings", "storedSource", "synonyms", "analyzers"):
            smaller = dict(cmd["definition"])
            del smaller[key]
            with self.assertRaises(Violation):
                check(expected, {**doc, "userCommand": {**cmd, "definition": smaller}}, self.env)

    def test_selector_conflicts_must_be_rejected_locally(self):
        conflict = next(s for s in search.modify().steps if "searchpeer.invalid" in s.rules)
        script = search_target.Script()
        with script.exchange(conflict, self.env), self.assertRaises(Violation):
            script.respond(self.doc)
        with self.assertRaises(Violation):
            script.respond(self.doc)

    def test_dont_credit_an_altered_service_or_misordered_receipt(self):
        command = self.plan.steps[3]
        with self.assertRaises(Violation):
            check(command.expect, {"ok": 1.0, "indexesCreated": [search.NEAR, search.WORD]}, {})
        altered = replace(self.call, peer=())
        bad = replace(self.plan, steps=(*self.plan.steps[:2], altered, *self.plan.steps[3:]))
        for plan in (bad, replace(self.plan, profile="standalone")):
            with self.assertRaisesRegex(ValueError, "invalid search peer"):
                contract.validate([plan], contract.rulebook())

    def test_remote_cursor_requires_the_correct_continuation(self):
        query = search.text().steps[3]
        initial = {"search": search.COLL, "query": search.QUERY,
                   "collectionUUID": self.env["collection"], "$db": query.request["$db"]}
        script = search_target.Script()
        with self.assertRaisesRegex(Violation, "getMore"):
            with script.exchange(query, self.env):
                first = script.respond(initial)
                script.respond({"getMore": first["cursor"]["id"] + 1, "collection": search.COLL,
                                "$db": initial["$db"]})

    def test_service_score_is_not_a_local_field_and_empty_storage_is_a_result(self):
        stored = search.stored().steps[-1]
        batch = stored.expect.fields["cursor"].fields["firstBatch"]
        self.assertEqual(batch[-1], {"score": 0.125})
        for mistake in (batch[:-1], [search.DOCS[0], *batch[1:]],
                        [{**batch[0], "$searchScore": 0.875}, *batch[1:]]):
            with self.assertRaises(Violation):
                check(batch, mistake, {})
