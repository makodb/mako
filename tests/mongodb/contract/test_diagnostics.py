import unittest

import contract
from mongo80.diagnostics import diagnostic
from mongo80.terms import Bind, Elements, Kind, Long, Unsupported, Violation, check


class DiagnosticsTests(unittest.TestCase):
    def test_consistent_build_revision_and_typed_engine_list(self):
        expected = diagnostic({"buildInfo": 1}).expect
        value = {"ok": 1, "versionArray": [8, 0, 12, 0], "version": "8.0.12",
                 "gitVersion": "source", "debug": False, "storageEngines": ["disk"],
                 "maxBsonObjectSize": 2**24, "bits": 64, "modules": []}
        check(expected, value, {})
        check(expected, {**value, "version": "8.0.12-rc", "versionArray": [8, 0, 12, -49]}, {})
        for bad in ({"versionArray": [8, 1, 12, 0]}, {"versionArray": [8, 0, False, 0]},
                    {"version": "8.0.120"}, {"version": "8.0.1"}, {"bits": 0}, {"debug": 1},
                    {"storageEngines": []}, {"storageEngines": ["valid", None]}, {"modules": "none"},
                    {"maxBsonObjectSize": Long(2**24 + 1)}):
            env = {}
            with self.assertRaises(Violation):
                check(expected, {**value, **bad}, env)
            self.assertFalse(env)

    def test_only_the_requested_connection_is_described(self):
        auth = {"authenticatedUsers": [], "authenticatedUserRoles": []}
        record = {"resource": {"db": "accounts"}, "actions": ["find"]}
        extended = {**auth, "authenticatedUserPrivileges": [record]}
        ordinary = diagnostic({"connectionStatus": 1}).expect
        detailed = diagnostic({"connectionStatus": 1, "showPrivileges": True}).expect
        check(ordinary, {"ok": 1, "authInfo": auth}, {})
        check(detailed, {"ok": 1, "authInfo": extended}, {})
        for pattern, reply in ((ordinary, extended), (detailed, auth),
                               (ordinary, {**auth, "authenticatedUsers": [{"user": "unknown"}]}),
                               (detailed, {**auth, "authenticatedUserPrivileges": [{"actions": []}]})):
            with self.assertRaises(Violation):
                check(pattern, {"ok": 1, "authInfo": reply}, {})
        with self.assertRaises(Unsupported):
            diagnostic({"connectionStatus": 1, "showPrivileges": 1})

    def test_command_membership_and_variable_length_lists(self):
        expected = diagnostic({"listCommands": 1}).expect
        check(expected, {"ok": 1, "items": list(expected.required)}, {})
        check(expected, {"ok": 1, "commands": {k: {} for k in expected.required}}, {})
        with self.assertRaises(Violation):
            check(expected, {"ok": 1, "items": list(expected.required[:-1])}, {})
        with self.assertRaises(ValueError):
            list(contract.handles(Elements(Bind("new", Kind.NONEMPTY))))
        with self.assertRaises(Violation):
            check(Elements(Bind("new", Kind.NONEMPTY)), ["x"], {})
