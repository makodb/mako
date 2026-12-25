"""Accept unknown authentication names in the first hello response."""

from dataclasses import dataclass

from . import client_metadata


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


CASES = tuple(Mechanisms("handshake_mechanisms_" + state, advertised=names, rules=(RULE,))
              for state, names in (("arbitrary", (UNKNOWN,)), ("first", (UNKNOWN, KNOWN)),
                                   ("last", (KNOWN, UNKNOWN)), ("two", (UNKNOWN, "another")),
                                   ("empty", ()), ("known", (KNOWN,))))
