"""Built-in grants, database isolation and membership changes on open clients."""

from copy import deepcopy
import unittest

import contract
import run
from mongo80 import builtin_roles as b, replica, role_cases, search_service, secure
from mongo80.client import ClientHistory
from mongo80.terms import FreshPassword, Unsupported, Violation, check


def privilege(coll, *actions, db=b.DB):
    return {"resource": {"db": db, "collection": coll}, "actions": list(actions)}


def rows(step):
    return step.expect.fields["reply"].fields["cursor"].fields["firstBatch"]


class BuiltinRoles(unittest.TestCase):
    def test_read_has_an_exact_release_relation(self):
        step = next(b.histories()).steps[0]
        definition, db = step.expect, step.request["$db"]
        grants = [privilege(c, *sorted(b.READ), db=db) for c in ("system.js", "")]
        value = {**b.reference("read", db), "isBuiltin": True, "roles": [], "inheritedRoles": [],
                 "privileges": grants, "inheritedPrivileges": grants[::-1]}
        check(definition, {"ok": 1, "roles": [value]}, {})
        for field in ("privileges", "inheritedPrivileges"):
            alternate = deepcopy(grants)
            alternate[0]["actions"].remove("planCacheRead")
            for bad in (alternate, grants[:1], [*grants, privilege("", "insert", db=db)]):
                with self.assertRaises(Violation):
                    check(definition, {"ok": 1, "roles": [{**value, field: bad}]}, {})

    def test_projection_requires_every_positive_and_forbids_extra_selected_actions(self):
        result = b.privileges({"dbAdmin"})
        base = [privilege("", *sorted(b.DB_ADMIN)), privilege("system.profile", "find")]
        check(result, base, {})
        check(result, [*base, privilege("", "planCacheRead")], {})
        for bad in (base[:1], base[1:], [*base, privilege("", "find")],
                    [*base, privilege("reports", "find")], [*base, privilege("system.js", "insert")],
                    [*base, privilege("", "find", db=b.NEIGHBOR)], [*base, privilege("", 1)],
                    [*base, {"resource": {"cluster": True}, "actions": ["find"]}]):
            with self.assertRaises(Violation):
                check(result, bad, {})

    def test_builtin_union_respects_system_and_database_scope(self):
        for name, data, write, index, admin, js, profile in (
                ("read", 1, 0, 0, 0, 1, 0), ("readWrite", 1, 1, 1, 0, 1, 0),
                ("dbAdmin", 0, 0, 1, 0, 0, 1), ("userAdmin", 0, 0, 0, 1, 0, 0),
                ("dbOwner", 1, 1, 1, 1, 1, 1)):
            app = b.ordinary((name,))
            steps = [s for s in app.steps if s.request.get("clientSlot") == b.ACTOR and s.command]
            for cmd, key, status in (("find", b.COLLECTION, data), ("insert", b.COLLECTION, write),
                                     ("createIndexes", b.COLLECTION, index), ("find", "system.js", js),
                                     ("find", "system.profile", profile), ("rolesInfo", b.reference("dbOwner"), admin)):
                targets = [s for s in steps if s.command == cmd and s.request["command"][cmd] == key]
                self.assertTrue(targets)
                for s in targets:
                    allowed = bool(status) and s.request["database"] == b.DB
                    self.assertIs(s.expect.fields["success"], allowed)
                    if not allowed:
                        reject = s.expect.fields["reply"]
                        check(reject, {"ok": 0, "code": 13, "errmsg": "denied"}, {})
                        with self.assertRaises(Violation):
                            check(reject, {"ok": 0, "code": 26, "errmsg": "missing"}, {})
        self.assertTrue(b.permits({"read", "dbAdmin"}, b.COLLECTION, "find"))
        self.assertFalse(b.permits({"read", "dbAdmin"}, b.COLLECTION, "insert"))

    def test_every_data_write_has_a_separate_observer(self):
        for names in ((), ("dbAdmin",), ("readWrite",)):
            plan = b.ordinary(names)
            reads = [rows(s) for s in plan.steps if s.request.get("clientSlot") == b.OBSERVER and s.command == "find"]
            self.assertEqual(len(reads), 5)
            initial, added = {"_id": 1, "v": 2}, {"_id": 2, "v": 11}
            changed = [[initial, added], [{"_id": 1, "v": 5}, added], [{"_id": 1, "v": 10}, added], [added]]
            self.assertEqual(reads[:-1], changed if names == ("readWrite",) else [[initial]] * 4)
            self.assertEqual(reads[-1], [{"_id": 1, "v": 7}])

    def test_user_changes_keep_the_same_client_and_preserve_overlapping_grants(self):
        plan = b.live()
        slots = [s.request.get("clientSlot", 0) for s in plan.steps if s.request["api"] == secure.OPEN]
        self.assertEqual(slots, [0, b.OBSERVER, b.ACTOR])
        for s in plan.steps:
            if s.command == "createUser":
                self.assertIsInstance(s.request["command"]["pwd"], FreshPassword)
        for cmd, decisions in (("find", [True, True, True, False, False, True, True]),
                               ("insert", [False, True, True, False, False, False, False]),
                               ("listIndexes", [True, True, False, True, True, True])):
            actual = [s.expect.fields["success"] for s in plan.steps
                      if s.command == cmd and s.request.get("clientSlot") == b.ACTOR]
            self.assertEqual(actual, decisions)
        self.assertEqual([rows(s) for s in plan.steps
                          if s.command == "find" and s.request.get("clientSlot") == b.OBSERVER][-1],
                         [{"_id": 1, "v": 2}, {"_id": 2, "v": 11}, {"_id": 3, "v": 11}])

    def test_invalid_transition_or_pipeline_cannot_create_a_grant(self):
        app = b.Application(["read"])
        original = len(app.calls)
        for action in (lambda: app.change("read", True), lambda: app.change("dbAdmin", False),
                       lambda: app.command({"aggregate": b.COLLECTION, "pipeline": [{"$out": "other"}]}),
                       lambda: app.command({"delete": "other", "deletes": []})):
            with self.assertRaises(Unsupported):
                action()
            self.assertEqual(len(app.calls), original)

    def test_focused_selections_do_not_reuse_each_others_clients(self):
        for suite, producer in (("roles", role_cases), (search_service.SUITE, search_service), (b.SUITE, b)):
            cases = contract.compile_plans(suite)
            self.assertEqual([p.name for p in cases if isinstance(p, ClientHistory)],
                             [p.name for p in producer.clients()])
        units = [batch for profile, batch in run.deployments(run.selected(b.SUITE, None))
                 if profile == replica.SECURE]
        self.assertEqual(len(units), len(list(b.clients())))
        for setup, case in units:
            self.assertEqual(setup.name, replica.SECURE_INIT)
            self.assertEqual(case.profile, replica.SECURE)
