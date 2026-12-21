"""Initial C handshake and generic database-command helper.

Each conditional case sends exactly one published input to a private
scripted peer. The injected error is a stimulus for client checks only.
"""

from dataclasses import dataclass, replace

from . import stable, stable_client
from .client import Call, ClientHistory
from .terms import Contains, TextIncludes, ok, require


API = "mongoc_database_command_simple"
APIS = (API, "mongoc_client_set_server_api")
DATABASE = "versioned-api-tests"
UNSUPPORTED = "server_will_never_support_this_api_version"
MANUAL = "runcommand-helper-no-api-version-declared"
DEPRECATED = "test-commands-deprecation-errors"
STRICT = "test-commands-strict-mode"


def command(body, config, rules, failure=None):
    version = stable_client.api_fields(config)
    require(config is None or set(stable.API_KEYS).isdisjoint(body), "no combined declarations")
    name = next(iter(body))
    sent = {**body, **version.fields}
    omit = tuple(k for k in stable.API_KEYS if k not in sent)
    event = {"name": name, "database": DATABASE, "command": Contains(sent, omit)}
    request = {"api": API, "database": DATABASE, "command": body}
    response = {"events": [event], "success": failure is None}
    if failure:
        response.update(reply=Contains(failure),
                        error=Contains({"domain": "server", "code": failure["code"],
                                        "message": TextIncludes((failure["errmsg"],))}))
    else:
        response.update(reply=ok())
    return Call(rules, name, request, Contains(response, () if failure else ("error",)))


# Explicitly false is a separate state from an unset option.
CONFIGS = (None, {"version": "1"}, {"version": "1", "strict": True},
           {"version": "1", "deprecationErrors": True},
           {"version": "1", "strict": False, "deprecationErrors": False},
           {"version": "1", "strict": True, "deprecationErrors": True})


def histories():
    for i, config in enumerate(CONFIGS):
        setup = () if config is None else (stable_client.configure(config),)
        rule = "client.api_omitted" if config is None else "client.api_declared"
        call = command({"ping": 1}, config, ("client.api_ping", "client.monitor", rule))
        yield ClientHistory("driver-api_ping_" + str(i), (*setup, call))


@dataclass(frozen=True)
class Case:
    name: str
    config: dict | None
    body: dict
    suite: str | None = None
    index: int = 0

    @property
    def rules(self):
        return ("client.api_connect",) + (("client.api_helper",) if self.suite else ())

    @property
    def parameters(self):
        if self.suite == MANUAL:
            return {"requireApiVersion": False}
        if self.suite == STRICT:
            return {"enableTestCommands": True}
        if self.suite == DEPRECATED:
            return {"enableTestCommands": True, "acceptApiVersion2": True, "requireApiVersion": False}
        require(self.suite is None, "unreviewed conditional command")
        return {}

    def greeting(self):
        modern = self.config is not None
        return Contains({"name": "hello" if modern else "isMaster", "opcode": 2013 if modern else 2004,
                         "namespace": "admin" if modern else "admin.$cmd", "helloOk": True,
                         "declaration": stable_client.api_fields(self.config)})

    def hello(self):
        key = "isWritablePrimary" if self.config else "ismaster"
        return {"ok": 1.0, key: True, "helloOk": True, "minWireVersion": 0, "maxWireVersion": 25,
                "maxWriteBatchSize": 100000, "maxBsonObjectSize": 16777216, "maxMessageSizeBytes": 48000000}

    def error(self):
        if self.suite is None:
            return None
        if self.suite == MANUAL:
            flag = "api.version" if "apiVersion" in self.body else "api.required"
            code, name = stable.ERRORS[flag]
            detail = "scripted version option rejection"
        elif self.suite == STRICT:
            code, name = stable.ERRORS["api.strict"]
            detail = next(iter(self.body)) + " is not in API Version " + self.config["version"]
        else:
            require(self.suite == DEPRECATED, "unknown API helper failure")
            code, name = 324, "APIDeprecationError"
            detail = next(iter(self.body)) + " is deprecated in API Version " + self.body["apiVersion"]
        return {"ok": 0, "code": code, "codeName": name, "errmsg": "command " + detail}

    def compile(self):
        setup = ()
        if self.config is not None:
            setup = (replace(stable_client.configure(self.config), rules=("client.api_connect",)),)
        error = self.error()
        step = command(self.body, self.config, self.rules, error)
        return ClientHistory(self.name, (*setup, step)), (error or {"ok": 1.0},)


CASES = tuple(Case("api_hello_" + str(i), config, {"ping": 1}) for i, config in enumerate(CONFIGS)) + (
    Case("api_raw_unknown", None, {"ping": 1, "apiVersion": UNSUPPORTED}, MANUAL),
    Case("api_raw_missing", None, {"ping": 1, "apiStrict": True}, MANUAL, 1),
    Case("api_test_strict", {"version": "1", "strict": True}, {"testVersion2": 1}, STRICT),
    Case("api_test_deprecated", None, {"testDeprecationInVersion2": 1, "apiVersion": "2",
                                      "apiDeprecationErrors": True}, DEPRECATED),
)
