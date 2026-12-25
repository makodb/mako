"""Private write-error inputs for the removed storage engine response."""

from dataclasses import dataclass, replace

from . import monitored_concern, write_responses
from .session_client import SessionClient
from .terms import Bind, Contains, Kind, Long, Ref

WRITE = "mongoc_client_write_command_with_opts"
APIS = (*write_responses.APIS, WRITE, "mongoc_client_start_session", "mongoc_client_session_get_lsid",
        "mongoc_client_session_append", "mongoc_client_session_destroy")
PREFIX = "Transaction numbers"
MESSAGE = ("This MongoDB deployment does not support retryable writes. "
           "Please add retryWrites=false to your connection string.")
RULE = "client.retry_storage"
CONTROL = "client.retry_storage_control"
DB = "test"


@dataclass(frozen=True)
class Case:
    name: str
    code: int
    text: str

    @property
    def rewrite(self):
        return self.code == 20 and self.text.startswith(PREFIX)

    @property
    def rules(self):
        return (RULE if self.rewrite else CONTROL,)

    def hello(self):
        return monitored_concern.Case().hello()

    def compile(self):
        c = SessionClient(self.name)
        c.start()
        handle = c.active
        body = {"findandmodify": "coll"}
        failed = {"ok": 0, "code": self.code, "errmsg": self.text}
        msg = MESSAGE if self.rewrite else self.text
        error = Contains({"domain": "server", "code": self.code, "message": msg})
        result = Contains({**failed, "errmsg": msg})

        def event(identifier):
            fields = {**body, "lsid": {"id": identifier}, "txnNumber": Long(1)}
            return {"name": "findandmodify", "database": DB,
                    "command": Contains(fields, ("autocommit", "startTransaction"))}

        c.method("write_command_with_opts", self.rules[0], {"command": body, "database": DB, "useSession": True},
                 command="findAndModify", success=False, events=[event(handle)], reply=result, error=error)
        c.end()
        # Bind independently in each observer, then compare the session handle.
        sent = event(Bind(handle.name, Kind.UUID4))
        end = Contains({"endSessions": [{"id": Ref(handle.name, Kind.UUID4)}]}, ("lsid", "txnNumber", "autocommit"))
        close = {"name": "endSessions", "database": "admin", "command": end}
        steps = tuple(replace(step, rules=self.rules) for step in c.calls)
        plan = replace(c.finish(), name=self.name, steps=steps, retry_writes=True)
        return plan, ((sent, failed), (close, {"ok": 1.0}))


STORAGE = (
    Case("retry_storage_engine", 20, "Transaction numbers are great"),
    Case("retry_storage_prefix", 20, PREFIX),
    Case("retry_storage_code", 13, "Transaction numbers are great"),
    Case("retry_storage_offset", 20, "Other Transaction numbers"),
    Case("retry_storage_case", 20, "transaction numbers"),
)
CASES = (*write_responses.CASES, *STORAGE)
