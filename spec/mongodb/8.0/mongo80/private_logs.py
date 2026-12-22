"""Driver-only command log redaction for inert, closed protocol scripts."""

from dataclasses import dataclass, replace

from . import api_peer, client_batches, command_logs as logs, private_events, stable
from .client import Call, ClientHistory
from .terms import Bind, Contains, IfPresent, Kind, Long, Ref, TextIncludes, require


DATABASE = "logging-redaction-tests"
APPLICATION = "commandLoggingRedactionTest"
SUITE = logs.ROOT + "redacted-commands"
APIS = tuple(s.request["api"] for s in logs.install()) + (
    api_peer.API, logs.COMPONENT, logs.LEVEL, logs.DATA, logs.ENTRY + "get_component",
    logs.ENTRY + "get_level", logs.ENTRY + "get_message_string")
REDACT = "client.log_secret"
NETWORK = "client.log_disconnect"
GREETING = "client.log_greeting"
ALLOWED = ("code", "codeName", "errorLabels")
PAYLOAD = "inert-logging-marker"
PASSWORD = "redaction-marker"


@dataclass(frozen=True)
class LogClient(ClientHistory):
    application: str = APPLICATION


def interrupted(body):
    name = next(iter(body))
    if name == "authenticate":
        return {k: v for k, v in body.items() if k != "db"}
    if name == "saslStart":
        return {name: 1, "payload": PAYLOAD, "mechanism": "MONGODB-X509"}
    if name == "saslContinue":
        return {**body, "payload": PAYLOAD}
    require(name in ("createUser", "updateUser"), "private connection loss input")
    return {**body, "pwd": PASSWORD}


def record(command, phase, index, body, reply):
    visible = private_events.visible(body)
    started = phase == "started"
    fields = {"message": "Command " + phase, "commandName": command, "databaseName": DATABASE,
              "requestId": Bind("request" + str(index), Kind.INTEGER) if started else Ref("request" + str(index)),
              "operationId": Bind("operation" + str(index), Kind.INT64) if started else Ref("operation" + str(index)),
              "serverHost": Kind.NONEMPTY, "serverPort": Kind.POSITIVE, "driverConnectionId": IfPresent(Kind.INTEGER),
              "serverConnectionId": IfPresent(Long(837))}
    parsed = {}
    if not started:
        fields["durationMS"] = Kind.NONNEGATIVE_NUMBER
    if phase == "failed":
        if reply is None:
            fields["failure"] = {"message": Kind.NONEMPTY, "domain": Kind.POSITIVE, "code": Kind.POSITIVE,
                                 "errorLabels": IfPresent([])}
        else:
            fields["failure"] = {k: reply[k] for k in ALLOWED if k in reply}
    else:
        key = "command" if started else "reply"
        fields[key] = Kind.NONEMPTY if visible else "{}"
        parsed[key] = Contains(body if started else reply) if visible else {}
    return logs.entry(phase, fields, parsed)


@dataclass(frozen=True)
class Case:
    index: int
    source: private_events.Case
    close: bool = False

    @property
    def name(self):
        return "log_redaction_" + str(self.index)

    @property
    def rules(self):
        return (GREETING,) if self.source.index >= 9 else (NETWORK,) if self.close else (REDACT,)

    def hello(self):
        return self.source.hello()

    def greeting(self):
        return Contains({**client_batches.GREETING.fields, "client": Contains({"application": {"name": APPLICATION}})})

    def compile(self):
        require(self.source in private_events.CASES and self in CASES, "reviewed private redaction example")
        calls = [replace(step, rules=self.rules) for step in logs.install()]
        script = []
        for i, original in enumerate(self.source.commands):
            body = interrupted(original) if self.close else original
            name = next(iter(body))
            visible = private_events.visible(body)
            wire = {"name": name, "database": DATABASE, "command": Contains(body, stable.API_KEYS)}
            event = {**wire, "command": wire["command"] if visible else {}}
            failed = name in private_events.PRIVATE
            result = {"events": [event], "success": not failed}
            if self.close:
                require(failed and len(self.source.commands) == 1, "one disconnect after the request")
                reply = None
                result["error"] = Contains({"domain": "other", "code": Kind.POSITIVE, "message": Kind.NONEMPTY})
            elif failed:
                reply = {"ok": 0, "code": 2, "codeName": "BadValue", "errorLabels": [],
                         "errmsg": "inert command rejected", "details": {"example": "private"}}
                result["reply"] = Contains(reply)
                result["error"] = Contains({"domain": "server", "code": reply["code"],
                                            "message": TextIncludes((reply["errmsg"],))})
            else:
                role = "isWritablePrimary" if name == "hello" else "ismaster"
                reply = {"ok": 1, role: True}
                result["reply"] = Contains(reply)
            script.append((wire, reply))
            result["logs"] = [record(name, phase, i, body, reply)
                              for phase in ("started", "failed" if failed else "succeeded")]
            request = {"api": api_peer.API, "command": body, "database": DATABASE, "observeLogs": True}
            calls.append(Call(self.rules, name, request, Contains(result, () if failed else ("error",))))
        calls.append(replace(logs.local(logs.SET, clear=True), rules=self.rules))
        return LogClient(self.name, tuple(calls)), tuple(script)


# The server reply examples reuse the inert monitoring arguments. The two
# obsolete getnonce examples are excluded by the published version gates.
CASES = tuple(Case(2 * item.index + int(close), item, close)
              for item in private_events.CASES if item.index < 9 for close in (False, True)) + tuple(
    Case(item.index + 3, item) for item in private_events.CASES if item.index >= 9)
