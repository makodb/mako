"""Server handshake exception. No legacy reads, writes or general commands."""

from dataclasses import dataclass, replace

from .model import Model
from .terms import History, IfPresent, Kind, OneOf, Step


@dataclass(frozen=True)
class Greeting(Step):
    secondary_ok: bool = False
    limit: int = -1


def histories():
    for command in ("hello", "isMaster", "ismaster"):
        for secondary_ok in (False, True):
            label = {"isMaster": "mixed", "ismaster": "lower", "hello": "modern"}[command]
            name = f"legacy_{label}_{int(secondary_ok)}"
            model = Model(name, name, "admin")
            model.issue({"hello": 1})
            model.issue({"ping": 1})
            plain = model.finish().steps
            expect = plain[0].expect
            fields = {**expect.fields, "helloOk": IfPresent(Kind.BOOLEAN)}
            modern = replace(expect, fields=fields)
            if command != "hello":
                legacy = {**fields, "ismaster": fields["isWritablePrimary"]}
                del legacy["isWritablePrimary"]
                fallback = replace(expect, fields=legacy, absent=(*expect.absent, "isWritablePrimary"))
                expect = OneOf((modern, fallback))
            else:
                expect = modern
            first = Greeting(("wire.query_hello", "wire.query_reply", "wire.legacy_role"),
                             {command: 1, "helloOk": True}, expect,
                             secondary_ok=secondary_ok, limit=-1 if secondary_ok else 1)
            yield History(name, (first, *plain))
