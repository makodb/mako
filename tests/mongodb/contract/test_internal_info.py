import unittest

from mongo80 import internal_info as info
from mongo80.terms import Bind, Contains, Elements, Kind, Violation, check


LOCK = {"mode": "IS", "convertMode": "NONE", "enqueueAtFront": False, "compatibleFirst": False,
        "debugInfo": "find", "clientInfo": {"desc": "reader"}}
RESOURCE = {"resourceId": "collection", "granted": [], "pending": [LOCK]}


class DiagnosticTests(unittest.TestCase):
    def test_backup_grant_can_be_at_any_position(self):
        held = {**RESOURCE, "resourceId": "global", "granted": [LOCK]}
        for locks in ([held], [held, RESOURCE], [RESOURCE, held]):
            check(info.report(True), {"ok": 1, "lockInfo": locks}, {})
        for locks in ([], [RESOURCE]):
            result = {"ok": 1, "lockInfo": locks}
            check(info.report(), result, {})
            with self.assertRaises(Violation):
                check(info.report(True), result, {})

    def test_granted_and_pending_require_valid_modes_and_flags(self):
        for queue in ("granted", "pending"):
            for mode in ("IS", "IX", "X", "S"):
                item = {**RESOURCE, queue: [{**LOCK, "mode": mode}]}
                check(info.report(), {"ok": 1, "lockInfo": [item]}, {})
            for change in ({"mode": "bad"}, {"enqueueAtFront": 0}, {"compatibleFirst": 1}, {"clientInfo": "c"}):
                item = {**RESOURCE, queue: [{**LOCK, **change}]}
                with self.assertRaises(Violation):
                    check(info.report(), {"ok": 1, "lockInfo": [item]}, {})

    def test_conversion_metadata_and_router_scope(self):
        item = {k: v for k, v in LOCK.items() if k != "convertMode"}
        def reply(lock):
            return {"ok": 1, "lockInfo": [{**RESOURCE, "pending": [], "granted": [lock]}]}
        grant = info.locks(held=True)
        check(grant.expect, reply(item), {})
        check(grant.review.expect, reply(LOCK), {})
        with self.assertRaises(Violation):
            check(grant.review.expect, reply(item), {})
        for malformed in (None, "", "unlocked", 0):
            with self.assertRaises(Violation):
                check(grant.expect, reply({**item, "convertMode": malformed}), {})
        routed = list(info.histories())[-1].steps[1]
        check(routed.expect, reply(item), {})
        check(routed.review.expect, {"ok": 0}, {})
        with self.assertRaises(Violation):
            check(routed.expect, {"ok": 1}, {})

    def test_existential_member_cannot_capture_a_binding(self):
        env = {}
        pattern = Elements(Kind.DOCUMENT, some=Contains({"id": Bind("unsafe", Kind.INTEGER)}))
        with self.assertRaises(Violation):
            check(pattern, [{"id": 7}], env)
        self.assertFalse(env)

    def test_client_information_excludes_command_metadata(self):
        status = {"ok": 1, "operationTime": 10, "$clusterTime": {"clusterTime": 10}}
        check(info.client_info(), {**status, "you": "127.0.0.1:65535"}, {})
        for bad in ("127.0.0.1:0", "127.0.0.1:003", "127.0.0.1:65536", "localhost:7", "127.0.0.1:１", 1):
            with self.assertRaises(Violation):
                check(info.client_info(), {**status, "you": bad}, {})
        for reply in (status, {**status, "example": "client"}, {**status, "code": 0}, {"ok": 0, "msg": "failed"}):
            with self.assertRaises(Violation):
                check(info.client_info(), reply, {})

    def test_independent_socket_identity(self):
        import wire
        from unittest.mock import Mock, patch
        _, who, follow = info.diagnostic()
        client = Mock()
        address = "127.0.0.1:40500"
        client.getsockname.return_value = ("127.0.0.1", 40500)
        env = {}
        with patch.object(wire, "observe", return_value={"ok": 1, "you": address}):
            wire.exchange(client, 2, who, env)
        self.assertEqual(env[info.CALLER.name], address)
        self.assertEqual(wire.resolve(follow.request, env)["client"], address)
        row = {"client": address, "desc": "conn9", "connectionId": 9}
        check(follow.expect, {"ok": 1, "inprog": [row]}, env)
        for rows in ([], [row, row], [dict(row, client="127.0.0.1:40501")]):
            with self.assertRaises(Violation):
                check(follow.expect, {"ok": 1, "inprog": rows}, env)
        with patch.object(wire, "observe", return_value={"ok": 1, "you": "127.0.0.1:40501"}):
            with self.assertRaises(Violation):
                wire.exchange(client, 2, who, {})
