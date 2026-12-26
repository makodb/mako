"""Accept unknown authentication names in the first hello response."""

from dataclasses import dataclass, replace

from . import client_metadata
from .terms import same_pattern


APIS = client_metadata.APIS
SUITE = "handshake-mechanisms"
RULE = "client.handshake_unknown_mechanism"
FIELD = "saslSupportedMechs"
UNKNOWN = "unknownMechanism"
KNOWN = "SCRAM-SHA-256"


@dataclass(frozen=True)
class Mechanisms(client_metadata.Case):
    advertised: tuple = ()

    def hello(self):
        return {**super().hello(), FIELD: list(self.advertised)}


@dataclass(frozen=True)
class NoCredentials(client_metadata.Case):
    database: str = ""
    source: str | None = None

    def greeting(self):
        expected = super().greeting()
        return replace(expected, fields={**expected.fields, "authFields": []})


PREFIX = "handshake_without_credentials_"
NO_AUTH = "client.handshake_no_credentials"
RESPONSES = tuple(Mechanisms("handshake_mechanisms_" + state, advertised=names, rules=(RULE,))
                  for state, names in (("arbitrary", (UNKNOWN,)), ("first", (UNKNOWN, KNOWN)),
                                       ("last", (KNOWN, UNKNOWN)), ("two", (UNKNOWN, "another")),
                                       ("empty", ()), ("known", (KNOWN,))))
SOURCES = tuple(NoCredentials(f"{PREFIX}{i}_{j}", rules=(NO_AUTH,), database=database, source=source)
                for i, database in enumerate(("", "test"))
                for j, source in enumerate((None, "test", "admin", "$external")))
CASES = (*RESPONSES, *SOURCES)


def settings(plan):
    for case in SOURCES:
        if case.name == plan.name and same_pattern(plan, case.compile()[0]):
            return case.database, case.source
    raise ValueError("unregistered credential-free URI")
