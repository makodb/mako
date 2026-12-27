"""Derive the explicit provider, credential binding and invalid-master source cases."""

from base64 import b64encode
import json

from mongo80 import key_contexts, key_vault as v, kms, vault_explicit as local
import published_explicit as explicit
import published_vault as vault


CONFIG = "kmsProviders-"
LITERAL = CONFIG + "explicit_kms_credentials"
MIXED = CONFIG + "mixed_kms_credential_fields"
TEMPLATE = CONFIG + "placeholder_kms_credentials"
INVALID = "createDataKey-kms_providers-invalid"
LABELS = {"aws": "AWS", "azure": "Azure", "gcp": "GCP", "kmip": "KMIP"}
# Public test identifiers from the driver release. They never enter a live request.
AWS = {"key": "arn:aws:kms:us-east-1:579766882180:key/89fcc2c4-08b0-4bd9-9f25-e30687b580d0", "region": "us-east-1"}
AZURE = {"keyVaultEndpoint": "drivers-3392-key-vault.vault.azure.net", "keyName": "drivers-3392-keyname"}
GCP = {"projectId": "devprod-drivers", "location": "global", "keyRing": "key-ring-csfle", "keyName": "key-name-csfle"}
MASTER = {"aws": AWS, "azure": AZURE, "gcp": GCP, "kmip": None}
BINARY = {"$$type": "binData"}


def provider_fields(file):
    if file == INVALID:
        return {"aws": explicit.providers()["aws"]}
    if file == MIXED:
        fields = explicit.providers()
        return {name: {**fields[name], key: key} for name, key in
                (("aws", "accessKeyId"), ("azure", "tenantId"), ("gcp", "email"))}
    if file == LITERAL:
        literals = {k: {f: f for f in fields} for k, fields in explicit.PLACEHOLDERS.items()}
        literals["gcp"]["privateKey"] = b64encode(b"privateKey\n").decode()
        literals["local"]["key"] = b64encode(b"key" * 32).decode()
        return literals
    return explicit.providers(":name1" if file == local.NAMED else "")


def bindings(providers):
    slots = {(name, field): {"provider": name, "field": field}
             for name, fields in providers.items() for field, value in fields.items() if value == kms.PLACEHOLDER}
    resolved = kms.substitute(providers, slots)
    # Only the slots are part of the contract. There is no environment read.
    return [resolved[name][field] for name, field in sorted(slots)]


def header(file):
    providers = provider_fields(file)
    opts = dict(vault.OPTIONS, kmsProviders=providers)
    client = vault.CLIENT
    if file.startswith(CONFIG):
        client = {"id": "client0"}
    elif file == INVALID:
        client = dict(client, observeEvents=["commandStartedEvent", "commandSucceededEvent", "commandFailedEvent"])
    entities = [{"client": client}, {"clientEncryption": {"id": vault.ENTITY, "clientEncryptionOpts": opts}}]
    result = {"description": file, "schemaVersion": "1.18" if file == local.NAMED else "1.8",
              "runOnRequirements": vault.GUARD, "createEntities": entities}
    if file in (local.CREATE, local.NAMED):
        entities.extend(vault.ENTITIES[2:])
        result["initialData"] = [{**vault.NAMESPACE, "documents": []}]
    return result


def create(provider, *, named=False, delegated=False):
    name = provider + (":name1" if named else "")
    options = {"delegated": True} if delegated else MASTER[provider]
    master = kms.master(name, options, c_driver=True)
    if provider == "kmip":
        master["keyId"] = {"$$type": "string"}
    key = {"_id": BINARY, "keyMaterial": BINARY, "creationDate": {"$$type": "date"},
           "updateDate": {"$$type": "date"}, "status": {"$$exists": True}, "masterKey": master}
    cmd = {"insert": v.COLL, "documents": [key], **v.WC}
    event = {"commandStartedEvent": {"databaseName": v.DB, "command": cmd}}
    args = {"kmsProvider": name}
    if options is not None:
        args["opts"] = {"masterKey": options}
    op = {"name": local.CREATE, "object": vault.ENTITY, "arguments": args, "expectResult": BINARY}
    title = "create data key with " if provider == "aws" else "create datakey with "
    title += ("named " if named else "") + LABELS[provider] + (" delegated" if delegated else "") + " KMS provider"
    return {"description": title, "operations": [op], "expectEvents": [{"client": "client0", "events": [event]}]}


def invalid():
    for name, value, description in (("aws", {}, "without required master key fields"),
                                     ("local", kms.BAD_LOCAL, "with invalid master key field"),
                                     ("aws", dict(AWS, region="invalid"), "with invalid master key")):
        args = {"kmsProvider": name, "opts": {"masterKey": value}}
        op = {"name": local.CREATE, "object": vault.ENTITY, "arguments": args, "expectError": {"isClientError": True}}
        yield {"description": "create data key " + description, "operations": [op],
               "expectEvents": [{"client": "client0", "events": []}]}


def cases(inputs, root=None):
    for file in (LITERAL, MIXED, TEMPLATE, INVALID, local.CREATE, local.NAMED):
        config = file.startswith(CONFIG)
        path = ("unified/" if config else v.ROOT) + file + ".json"
        head = header(file)
        if config:
            tests = [{"description": "", "operations": []}]
        elif file == INVALID:
            tests = list(invalid())
        else:
            tests = [create(name, named=file == local.NAMED) for name in LABELS]
            if file == local.CREATE:
                tests.append(create("kmip", delegated=True))
        if root is not None:
            source = json.loads((root / "src/libmongoc/tests/json" / path).read_bytes())
            public = source.pop("tests")
            vault.exact(source, head)
            # The remaining explicit local cases have their own live projection.
            if file in local.TESTS and tuple(range(len(tests), len(public))) == local.TESTS[file]:
                public = public[:len(tests)]
            vault.exact(public, tests)
        for i, test in enumerate(tests):
            provider = [] if config else [test["operations"][0]["arguments"]["kmsProvider"]]
            case = {"suite": path, "testIndex": i, "model": "kms_options", "fileRequirements": vault.GUARD,
                    "createEntities": head["createEntities"], "requires": ["clientSideEncryption", *provider],
                    "credentialSlots": bindings(provider_fields(file)), **test}
            if "initialData" in head:
                case["initialData"] = head["initialData"]
            if config:
                mode = {LITERAL: "literal", MIXED: "mixed", TEMPLATE: "marked"}[file]
                case.update(explicitHistory="qe-kms-constructor-" + mode, explicitCheck="configuration")
            if file in (local.CREATE, local.NAMED):
                args = test["operations"][0]["arguments"]
                options = args.get("opts", {}).get("masterKey")
                delegated = bool(options and options.get("delegated"))
                probe = key_contexts.history(args["kmsProvider"], delegated)
                original = kms.master(args["kmsProvider"], options, c_driver=True)
                master = probe.steps[0].request["master"]
                vault.exact(sorted(master), sorted(original))
                for field in ("provider", "region", "location", "delegated"):
                    vault.exact(master.get(field), original.get(field))
                case.update(explicitHistory=probe.name, explicitCheck="dataKeyProvider")
            if file == INVALID and i == 0:
                case.update(explicitHistory="qe-aws-default-empty", explicitCheck="emptyAWSMasterKey")
            if file == INVALID and i == 2:
                # Keep the region and the error assertions. The public key
                # identifier never enters a request. A local callback refuses
                # the connection so this cannot establish a provider response.
                case.update(explicitHistory="qe-aws-default-region-text", explicitCheck="refusedAWSRegion")
            if file == INVALID and i == 1:
                case.update(explicitHistory="vault-invalid-local-master-0", explicitCheck="masterKey")
            yield case
