"""Exercise the key lookup preceding each published remote-provider operation."""

from dataclasses import dataclass, replace

from . import key_contexts as context, key_vault as v, qe_equality, queryable as q, vault_explicit as local
from .client import Call
from .terms import Contains, TextIncludes, require


API = "mongocrypt_ctx_explicit_encrypt_init"
LOOKUP = "client.provider_filter"
MISSING = "client.provider_missing"
PENDING = "client.provider_pending"
ACCESS = "accessToken-"
AWS = "awsTemporary"
KMS = {"azureKMS": ("azure",), "gcpKMS": ("gcp",), "kmipKMS": ("kmip", "kmip_delegated")}
FILES = {ACCESS + "azure": 2, ACCESS + "gcp": 2, AWS: 2, **{f: len(names) for f, names in KMS.items()}}


@dataclass(frozen=True)
class Selection:
    file: str
    index: int

    def __post_init__(self):
        require(self.file in FILES and type(self.index) is int and 0 <= self.index < FILES[self.file],
                "published field encryption lookup")

    @property
    def label(self):
        return f"provider-lookup-{self.file.lower()}-{self.index}"

    @property
    def provider(self):
        if self.file == AWS:
            return "aws"
        if self.file.startswith(ACCESS):
            return self.file[len(ACCESS):]
        return KMS[self.file][self.index].partition("_")[0]

    @property
    def alias(self):
        return self.file.startswith(ACCESS) and self.index == 1

    def documents(self, row):
        data = row["classicProviders"]
        if self.file == AWS:
            docs = [row["classicAWS"]["key"]]
        elif self.file.startswith(ACCESS):
            key = data["keys"][self.provider]
            docs = [dict(key, keyAltNames=["my-key"], **data["timestamps"][self.provider])]
        else:
            docs = [data["keys"][name] for name in KMS[self.file]]
        return v.decoded(docs)

    def configuration(self):
        settings = context.configuration(self.provider)
        if self.file == AWS:
            token = "bad" if self.index else "fixture-sessionToken"
            settings = dict(settings, sessionToken=token)
        return {self.provider: settings}

    def calls(self, key, *, present):
        selector = {"alias": {"keyAltName": "my-key"}} if self.alias else {"id": key["_id"]}
        request = {"api": API, "queryable": True, "message": {"v": "string0"},
                   "algorithm": local.DETERMINISTIC, "providers": self.configuration(), **selector}
        query = local.key_find(key, alternate=self.alias)["filter"]
        start = {"initialState": 3, "filter": query}
        if present:
            request["key"] = key
            host = context.HOSTS[self.provider]
            if self.provider == "azure":
                host = key["masterKey"]["keyVaultEndpoint"] + ":443"
            expected = context.route(self.provider, host)
            result = replace(expected, fields={**expected.fields, **start})
        else:
            error = Contains({"type": 1, "message": TextIncludes((qe_equality.NO_KEYS,))})
            result = Contains({"events": [], "success": False, **start, "state": 0, "error": error},
                              ("provider", "endpoint", "providerLength", "needed", "more", "output", "key"))
        yield Call((PENDING if present else MISSING,), None, request, result)
        find = {"find": v.COLL, "filter": query, **v.RC}
        read = v.readback(find, [key] if present else [])
        yield replace(read, rules=(LOOKUP,), request={**read.request, "clientSlot": 1})

    def program(self, inputs):
        row, = inputs
        docs = self.documents(row)
        key = docs[self.index] if self.file in KMS else docs[0]
        require(key["masterKey"]["provider"] == self.provider, "selected provider fixture")
        create, insert = q.seed(docs)
        steps = [q.plain(), create, *self.calls(key, present=False), insert, *self.calls(key, present=True)]
        return q.finish(self.label, steps)


def histories(inputs):
    for file, length in FILES.items():
        for i in range(length):
            yield Selection(file, i).program(inputs)
