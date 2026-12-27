"""Client metadata for a direct, nonpooled C connection.

The peer owns just one connection. A metadata change made after its
first ping cannot cause a second handshake on this or another socket.
"""

from dataclasses import dataclass, replace

from . import api_peer, apm, client_batches
from .client import Call, ClientHistory
from .terms import Contains, Distance, Kind, Long, TextIncludes, ok, require

APPEND = "mongoc_client_append_metadata"
SET_APP = "mongoc_client_set_appname"
APIS = (APPEND, SET_APP, api_peer.API, apm.NEW, *apm.HOOKS, apm.INSTALL, apm.FREE)
DATABASE = "test"
DELIMITER = " / "
WRAPPER = ("framework", "2.0", "Framework Platform")
CONNECT = "client.metadata_connection"
APP = "client.metadata_appname"
APPEND_RULE = "client.metadata_append"


def arguments(info):
    return {k: v for k, v in zip(("name", "version", "platform"), info, strict=True) if v is not None}


def accepted(info):
    require(type(info[0]) is str and all(type(v) is str and "\0" not in v for v in arguments(info).values()),
            "metadata arguments are C strings")
    return bool(info[0]) and all(DELIMITER not in s for s in arguments(info).values())


def metadata(before, appname, release=False):
    wrappers = []
    for info in before:
        if release and all(not value or any(prev[i] == value for prev in wrappers)
                           for i, value in enumerate(info)):
            continue
        if accepted(info) and info not in wrappers:
            wrappers.append(info)
    driver = {"name": DELIMITER.join(["mongoc", *(name for name, _, _ in wrappers)]),
              "version": DELIMITER.join(["2.6.1", *(version or "" for _, version, _ in wrappers
                                                      if version or not release)])}
    require(len(driver["name"].encode()) <= 64 and len(driver["version"].encode()) <= 32,
            "untruncated name and version")
    fields = {"driver": Contains(driver), "os": Contains({"type": Kind.NONEMPTY})}
    platforms = tuple(p for _, _, p in wrappers if p)
    if platforms:
        fields["platform"] = TextIncludes(platforms)
    if appname is not None:
        fields["application"] = {"name": appname}
    return Contains(fields, () if appname is not None else ("application",))


@dataclass(frozen=True)
class Case:
    name: str
    before: tuple = ()
    after: tuple = ()
    applications: tuple = ()
    late_name: str | None = None
    rules: tuple = (APPEND_RULE,)
    release: bool = False

    def hello(self):
        return {"ok": 1.0, "ismaster": True, "helloOk": True, "minWireVersion": 0, "maxWireVersion": 25,
                "maxWriteBatchSize": 100000, "maxBsonObjectSize": 16777216, "maxMessageSizeBytes": 48000000,
                "connectionId": Long(901)}

    def greeting(self):
        application = next((v for v in self.applications if len(v.encode()) <= 128), None)
        return Contains({**client_batches.GREETING.fields, "client": metadata(self.before, application, self.release),
                         "clientBytes": Distance(5, 512)})

    def compile(self):
        calls = [apm.registration(api) for api in (apm.NEW, *apm.HOOKS, apm.INSTALL, apm.FREE)]
        replies = []

        def local(api, success, **options):
            calls.append(Call(self.rules, None, {"api": api, **options},
                              Contains({"events": [], "success": success}, ("error",))))

        def ping():
            body = {"ping": 1}
            event = {"name": "ping", "database": DATABASE,
                     "command": Contains(body, ("client", "lsid", "apiVersion"))}
            req = {"api": api_peer.API, "database": DATABASE, "command": body, "observeApm": True}
            pair = apm.pair(event, len(replies), ok(), None, peer_connection=self.hello()["connectionId"])
            expected = {"callbacks": pair, "events": [event], "success": True, "reply": ok()}
            calls.append(Call(self.rules, "ping", req, Contains(expected, ("error",))))
            replies.append({"ok": 1.0})

        assigned = False
        for name in self.applications:
            valid = not assigned and len(name.encode()) <= 128
            local(SET_APP, valid, appName=name)
            assigned |= valid
        for info in self.before:
            local(APPEND, accepted(info), **arguments(info))
        ping()
        for info in self.after:
            local(APPEND, accepted(info), **arguments(info))
        if self.late_name is not None:
            local(SET_APP, self.release and not assigned and len(self.late_name.encode()) <= 128,
                  appName=self.late_name)
        if self.after or self.late_name is not None:
            ping()
        calls.append(apm.registration(apm.INSTALL, clear=True))
        return ClientHistory(self.name, tuple(replace(s, rules=self.rules) for s in calls)), tuple(replies)


PUBLISHED = Case("metadata_not_propagated", after=(WRAPPER,), rules=(CONNECT,))
CASES = (
    PUBLISHED,
    Case("metadata_before", before=(WRAPPER,)),
    Case("metadata_repeat", before=(WRAPPER, WRAPPER, ("second", "2.0", None))),
    Case("metadata_reject", before=(("", None, None), ("bad / library", "1", None),
                                    ("x", "bad / version", None), ("y", "3", "bad / platform"), WRAPPER)),
    Case("metadata_utf8", applications=("é" * 64 + "x", "é" * 64, "replaced"), rules=(APP,)),
    Case("metadata_late_name", late_name="too-late", rules=("client.metadata_late",)),
    Case("metadata_version_slot", before=(("A", None, None), ("B", "7", None)),
         rules=("client.metadata_alignment",)),
    Case("metadata_tuple", before=(("A", "1", None), ("B", "2", None), ("A", "2", None)),
         rules=("client.metadata_tuple",)),
)
CASES += tuple(replace(c, name=c.name + "_261", release=True, rules=(c.rules[0] + "_261",))
               for c in CASES if c.rules[0] in ("client.metadata_late", "client.metadata_alignment",
                                               "client.metadata_tuple"))
