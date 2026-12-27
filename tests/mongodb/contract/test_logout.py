import unittest

from mongo80 import logout, secure
from mongo80.terms import Violation, check


class LogoutTests(unittest.TestCase):
    def test_empty_login_has_no_privileges(self):
        check(logout.anonymous(), {"ok": 1, "authInfo": {"authenticatedUsers": [], "authenticatedUserRoles": []}}, {})
        for field in ("authenticatedUsers", "authenticatedUserRoles", "authenticatedUserPrivileges"):
            hidden = {"authenticatedUsers": [], "authenticatedUserRoles": [], field: [{"name": "viewer"}]}
            with self.assertRaises(Violation):
                check(logout.anonymous(), {"ok": 1, "authInfo": hidden}, {})
        _, first, command, second = logout.empty().steps
        self.assertEqual(first, second)
        self.assertEqual(command.request, {"logout": 1, "$db": "admin"})

    def test_reader_loses_access_only_on_the_existing_client(self):
        calls = logout.reader().steps
        opens = [i for i, s in enumerate(calls) if s.request["api"] == secure.OPEN]
        _, viewer, again = opens
        self.assertEqual(calls[viewer].request, calls[again].request)
        results = calls[viewer + 3:again]
        self.assertEqual([s.command for s in results], ["logout", "connectionStatus", "find"] * 2)
        for offset in (0, 3):
            logout_call, status, read = results[offset:offset + 3]
            self.assertEqual(logout_call.request["database"], calls[viewer].request["authSource"])
            self.assertIs(logout_call.expect.fields["success"], offset == 0)
            if offset:
                self.assertIn("client.logout_denied", logout_call.rules)
                self.assertEqual(logout_call.expect.fields["reply"].fields["code"].value, 13)
            self.assertEqual(status.expect.fields["reply"], logout.anonymous())
            self.assertFalse(read.expect.fields["success"])
            self.assertEqual(read.expect.fields["reply"].fields["code"].value, 13)
        self.assertTrue(calls[-1].expect.fields["success"])
