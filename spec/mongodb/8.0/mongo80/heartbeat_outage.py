"""Fail an application's initial heartbeat on private, non-responding seeds."""

from dataclasses import dataclass, replace

from . import client_batches, replica, topology_events as events, topology_logs as journal
from .terms import Contains, Elements, Kind, require


APPLICATION = "failingHeartbeatLoggingTest"
ERROR = "client.heartbeat_disconnect"
APIS = tuple(events.POOL + action for action in (
    "new_with_error", "set_error_api", "set_apm_callbacks", "set_structured_log_opts", "pop", "push", "destroy"
)) + (journal.log.LEVEL, journal.log.COMPONENT, journal.GET_MESSAGE, journal.log.DATA,
      journal.log.ENTRY + "get_level", journal.log.ENTRY + "get_component",
      "mongoc_apm_server_heartbeat_failed_get_awaited")


@dataclass(frozen=True)
class Case:
    suite: str
    profile: str
    seeds: int

    @property
    def name(self):
        return "heartbeat_unreachable_" + self.suite

    @property
    def rules(self):
        return (ERROR,)

    def hello(self):
        return None

    def greeting(self):
        return Contains({**client_batches.GREETING.fields,
                         "client": Contains({"application": {"name": APPLICATION}})})

    def compile(self):
        require(self in CASES, "reviewed heartbeat closure")
        calls = list(journal.heartbeat_steps(self.suite, ERROR, failed=True))
        wait = calls[-2]
        fields = {**wait.expect.fields, "matchedBeats": Elements(Kind.BOOLEAN, minimum=1, first=False)}
        calls[-2] = replace(wait, expect=replace(wait.expect, fields=fields))
        return journal.Journal(self.name, tuple(calls), self.profile, application=APPLICATION), ()


CASES = (Case("standalone", "standalone", 1), Case("sharded", replica.ROUTER, 1),
         Case("replicaset", replica.VOTERS, 3))
