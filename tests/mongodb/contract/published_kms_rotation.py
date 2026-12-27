"""Derive published key selection, bulk commands and failure atomicity."""

from dataclasses import dataclass
import json

from mongo80 import key_vault as v, kms, rotation_filters, vault_explicit as local, vault_writes as w
from mongo80.terms import require
import published_explicit as explicit
import published_kms as create
import published_vault as vault


DECRYPT = w.REWRAP + "-decrypt_failure"
ENCRYPT = w.REWRAP + "-encrypt_failure"
CURRENT = "current"
NAMED = tuple(name + ":name1" for name in kms.PROVIDERS) + (None, "aws:name2")
PLAIN = (None, "aws", "azure", "gcp", "kmip", "kmip", "local", CURRENT)
ROTATE = dict(create.AWS, key="arn:aws:kms:us-east-1:579766882180:key/061334ae-07a8-4ceb-a813-8135540e837d")
OTHER = dict(create.AWS, key="arn:aws:kms:us-east-1:857654397073:key/0f8468f0-f135-4226-aa0b-bd05c4c30df5")
BROKEN = {"aws": {"key": create.AWS["key"].replace("us-east-1", "us-east-2"), "region": "us-east-2"},
          "azure": {"keyVaultEndpoint": "invalid-vault-csfle.vault.azure.net", "keyName": "invalid-name-csfle"},
          "gcp": dict(create.GCP, keyRing="invalid-ring-csfle", keyName="invalid-name-csfle")}
TARGETS = {w.REWRAP: PLAIN, w.NAMED: NAMED, ENCRYPT: tuple(BROKEN), DECRYPT: ("local",)}


def config(row, file):
    named = file == w.NAMED
    providers = explicit.providers(":name1" if named else "")
    if named:
        providers[local.SECOND] = {"key": row[local.EXPLICIT]["master"]}
        providers["aws:name2"] = explicit.providers(":name2")["aws:name2"]
    opts = dict(vault.OPTIONS, kmsProviders=providers)
    docs = row[w.NAMED if named else w.REWRAP]
    if file == ENCRYPT:
        docs = [docs[4]]
    if file == DECRYPT:
        docs = [dict(docs[0], masterKey=kms.master("aws", BROKEN["aws"]))]
    return {"description": file, "schemaVersion": "1.18" if named else "1.8", "runOnRequirements": vault.GUARD,
            "createEntities": [{"client": vault.CLIENT},
                               {"clientEncryption": {"id": vault.ENTITY, "clientEncryptionOpts": opts}},
                               *vault.ENTITIES[2:]],
            "initialData": [{**vault.NAMESPACE, "documents": docs}]}


def event(command, include_name=False):
    value = {"databaseName": v.DB, "command": command}
    if include_name:
        value["commandName"] = next(iter(command))
    return {"commandStartedEvent": value}


def statement(master):
    assignment = {"masterKey": master, "keyMaterial": create.BINARY}
    change = {"$set": assignment, "$currentDate": {"updateDate": True}}
    return {"q": {"_id": create.BINARY}, "u": change, "multi": {"$$unsetOrMatches": False},
            "upsert": {"$$unsetOrMatches": False}}


def result(size):
    return {"insertedCount": 0, "matchedCount": size, "modifiedCount": size, "deletedCount": 0, "upsertedCount": 0,
            "insertedIds": {"$$unsetOrMatches": {}}, "upsertedIds": {}}


@dataclass(frozen=True)
class Case:
    file: str
    index: int

    def __post_init__(self):
        require(self.file in TARGETS and type(self.index) is int and 0 <= self.index < len(TARGETS[self.file])
                and self.provider is not None, "unmapped conditional rotation")

    @property
    def provider(self):
        return TARGETS[self.file][self.index]

    @property
    def delegated(self):
        return self.file == w.REWRAP and self.index == 5

    @property
    def failed(self):
        return self.file in (DECRYPT, ENCRYPT)

    def query(self):
        if self.failed or self.provider == CURRENT:
            return {}
        if self.provider == "aws:name2":
            return {v.NAMES: {"$eq": "aws:name1_key"}}
        return {v.NAMES: {"$ne": self.provider + ("_delegated" if self.delegated else "") + "_key"}}

    def selected(self, docs):
        query = self.query()
        if not query:
            return docs
        (op, name), = query[v.NAMES].items()
        return [d for d in docs if (name in d[v.NAMES]) == (op == "$eq")]

    def destination(self):
        if self.failed:
            return BROKEN.get(self.provider)
        if self.delegated:
            return {"delegated": True}
        if self.provider == "aws:name2":
            return OTHER
        base = self.provider.partition(":")[0]
        return ROTATE if base == "aws" else create.MASTER.get(base)

    def description(self):
        if self.file == DECRYPT:
            return "rewrap data key that fails during decryption due to invalid masterKey"
        if self.provider == CURRENT:
            return "rewrap with current KMS provider"
        if self.file == w.NAMED:
            part = " from aws:name1" if self.provider == "aws:name2" else ""
            return "rewrap" + part + " to " + self.provider
        title = "rewrap with " + ("invalid masterKey for " if self.failed else "new ")
        title += create.LABELS.get(self.provider, self.provider) + (" delegated" if self.delegated else "")
        return title + " KMS provider"

    def test(self, docs):
        query = self.query()
        selected = self.selected(docs)
        opts = {"provider": self.provider}
        dest = self.destination()
        if dest is not None:
            opts["masterKey"] = dest
        args = {"filter": query}
        current = self.provider == CURRENT
        if not current:
            args["opts"] = opts
        op = {"name": w.REWRAP, "object": vault.ENTITY, "arguments": args}
        operations = [op]
        events = [event({"find": v.COLL, "filter": query, **v.RC}, self.failed)]
        if self.failed:
            op["expectError"] = {"isClientError": True}
        else:
            if current:
                key = {"$$type": "object"}
            else:
                key = kms.master(self.provider, dest, c_driver=True)
                if self.provider.startswith("kmip"):
                    key["keyId"] = {"$$type": "string"}
            op["expectResult"] = {"bulkWriteResult": result(len(selected))}
            events.append(event({"update": v.COLL, "ordered": True,
                                 "updates": [statement(key) for _ in selected], **v.WC}))
            if current:
                rows = [{k: record[k] for k in ("_id", "masterKey")}
                        for record in sorted(selected, key=lambda d: d[v.NAMES][0])]
                operations.append({"name": "find", "object": "collection0",
                                   "arguments": {"filter": {}, "projection": {"masterKey": 1}, "sort": {v.NAMES: 1}},
                                   "expectResult": rows})
                events.append({"commandStartedEvent": {"commandName": "find"}})
        return {"description": self.description(), "operations": operations,
                "expectEvents": [{"client": "client0", "events": events}]}


def cases(inputs, root=None):
    row, = inputs
    for name, targets in TARGETS.items():
        path = v.ROOT + name + ".json"
        head = config(row, name)
        docs = head["initialData"][0]["documents"]
        if root is not None:
            data = json.loads((root / "src/libmongoc/tests/json" / path).read_bytes())
            tests = data.pop("tests")
            vault.exact(data, head)
            vault.exact(len(tests), len(targets))
        for i, target in enumerate(targets):
            if target is None:
                require(i in w.TESTS[name], "missing local rotation")
                continue
            case = Case(name, i)
            model = case.test(docs)
            if root is not None:
                vault.exact(tests[i], model)
            sources = [r["masterKey"]["provider"] for r in case.selected(docs)]
            providers = set([*sources, *([] if target == CURRENT else [target])])
            item = {"suite": path, "testIndex": i, "model": "kms_rotation", "fileRequirements": vault.GUARD,
                    "requires": ["clientSideEncryption", *sorted(providers)], "initialData": head["initialData"],
                    "createEntities": head["createEntities"], **model}
            if target == CURRENT or name == DECRYPT:
                item.update(explicitHistory="vault-rotation-" + str(int(name == DECRYPT)), explicitCheck="rewrap")
            elif name == ENCRYPT:
                item.update(explicitHistory=f"vault-rotation-declined-{target}-0", explicitCheck="rotationFailure")
            else:
                labels = rotation_filters.aliases(docs)
                indices = rotation_filters.matches(case.query(), labels)
                vault.exact([docs[i] for i in indices], case.selected(docs))
                label = rotation_filters.name(case.query())
                item.update(explicitHistory=f"vault-{label}-0", explicitCheck="rotationSelection")
            yield item
