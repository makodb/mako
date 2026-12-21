"""Command visibility rules for an unauthenticated, scripted C driver peer."""

from dataclasses import dataclass, replace

from . import api_peer, apm, stable
from .client import ClientHistory
from .terms import Contains, Long, require


DATABASE = "command-monitoring-tests"
APIS = (apm.NEW, *apm.HOOKS[:2], apm.INSTALL, apm.FREE, api_peer.API)
PRIVATE = ("authenticate", "saslStart", "saslContinue", "createUser", "updateUser")
HELLO = ("hello", "ismaster", "isMaster")
GREETINGS = ((9, ("hello",), True), (10, HELLO[1:], True), (11, ("hello",), False), (12, HELLO[1:], False))


def visible(body):
    name = next(iter(body))
    require(name in PRIVATE + HELLO, "published monitoring command")
    return name in HELLO and "speculativeAuthenticate" not in body


@dataclass(frozen=True)
class Case:
    index: int
    commands: tuple[dict, ...]

    @property
    def name(self):
        return "monitor_visibility_" + str(self.index)

    @property
    def rules(self):
        return ("client.apm_hide",) if self.index < 9 else ("client.apm_greeting",)

    def hello(self):
        # A client without sessions keeps the script to the selected commands.
        return {"ok": 1.0, "ismaster": True, "helloOk": True, "minWireVersion": 0, "maxWireVersion": 25,
                "maxWriteBatchSize": 100000, "maxBsonObjectSize": 16777216, "maxMessageSizeBytes": 48000000,
                "connectionId": Long(837)}

    def compile(self):
        setup = (apm.NEW, *apm.HOOKS[:2], apm.INSTALL, apm.FREE)
        calls = [replace(apm.registration(api), rules=self.rules) for api in setup]
        script = []
        for position, body in enumerate(self.commands):
            name = next(iter(body))
            disclose = visible(body)
            failed = name in PRIVATE
            if failed:
                reply = {"ok": 0, "code": 2, "errmsg": "inert command rejected"}
            else:
                role = "isWritablePrimary" if name == "hello" else "ismaster"
                reply = {"ok": 1, role: True}
            wire = {"name": name, "database": DATABASE, "command": Contains(body, stable.API_KEYS)}
            script.append((wire, reply))
            event = {**wire, "command": wire["command"] if disclose else {}}
            view = Contains(reply) if disclose else {}
            notifications = apm.pair(event, position, view, None)
            if failed:
                # This registration observes starts and successes only.
                notifications = notifications[:1]
            step = api_peer.command(body, None, self.rules, reply if failed else None)
            fields = {**step.expect.fields, "events": [event], "callbacks": notifications, "reply": Contains(reply)}
            calls.append(replace(step, request={**step.request, "database": DATABASE, "observeApm": True},
                                 expect=replace(step.expect, fields=fields)))
        calls.append(replace(apm.registration(apm.INSTALL, clear=True), rules=self.rules))
        return ClientHistory(self.name, tuple(calls)), tuple(script)


# The input certificate subject is rebound to an inert name. These commands
# contain no credentials, and no script can be selected for a deployment.
CASES = (
    Case(0, ({"authenticate": 1, "mechanism": "MONGODB-X509", "user": "CN=contract", "db": "$external"},)),
    Case(1, ({"saslStart": 1, "payload": "definitely-invalid-payload", "db": "admin"},)),
    Case(2, ({"saslContinue": 1, "conversationId": 0, "payload": "definitely-invalid-payload"},)),
    Case(4, ({"createUser": "private", "pwd": {}, "roles": []},)),
    Case(5, ({"updateUser": "private", "pwd": {}, "roles": []},)),
) + tuple(Case(index, tuple({name: 1, **({"speculativeAuthenticate": {"saslStart": 1}} if hidden else {})}
                            for name in names)) for index, names, hidden in GREETINGS)
