"""Static name and type analysis of the pinned Unified Test Format cases.

Scope follows unified-test-format.md lines 134–157, 399–413, 836–886
and 1985–1993. Resolve operations in declaration order, without
claiming that a callback ran or that an operation produced its result.
"""

from unified import shape


# The reviewed subset actually present in the C source release. A new
# operation or receiving type requires a decision before extraction.
OPERATIONS = {
    "collection": """aggregate bulkWrite countDocuments createChangeStream createFindCursor createIndex
        createSearchIndex createSearchIndexes deleteMany deleteOne distinct dropIndex dropIndexes dropSearchIndex
        estimatedDocumentCount find findOne findOneAndDelete findOneAndReplace findOneAndUpdate insertMany insertOne
        listIndexNames listIndexes listSearchIndexes mapReduce rename replaceOne updateMany updateOne updateSearchIndex""",
    "client": "appendMetadata clientBulkWrite close createChangeStream dropDatabase listDatabaseNames listDatabases",
    "database": """aggregate createChangeStream createCollection dropCollection listCollectionNames listCollections
        modifyCollection runCommand""",
    "clientEncryption": """addKeyAltName createDataKey decrypt deleteKey encrypt getKey getKeyByAltName getKeys
        removeKeyAltName rewrapManyDataKey""",
    "bucket": "delete deleteByName download downloadByName rename renameByName upload",
    "cursor": "close iterateUntilDocumentOrError",
    "stream": "close iterateUntilDocumentOrError",
    "session": "abortTransaction commitTransaction endSession getSnapshotTime startTransaction withTransaction",
    "testRunner": """assertCollectionExists assertCollectionNotExists assertDifferentLsidOnLastTwoCommands
        assertEventCount assertIndexExists assertIndexNotExists assertNumberConnectionsCheckedOut
        assertSameLsidOnLastTwoCommands assertSessionDirty assertSessionNotDirty assertSessionPinned
        assertSessionTransactionState assertSessionUnpinned assertTopologyType createEntities failPoint
        recordTopologyDescription runOnThread targetedFailPoint wait waitForEvent waitForPrimaryChange waitForThread""",
}
RESULTS = {"createChangeStream": "stream", "createFindCursor": "cursor",
           "getSnapshotTime": "timestamp", "upload": "bson"}
REFERENCES = {"client": "client", "session": "session", "thread": "thread",
              "topologyDescription": "topology", "priorTopologyDescription": "topology"}
# Three conditional catalog assertions use a database or collection
# instead of the special receiver. Preserve each discrepancy by site.
CATALOG = {"assertIndexNotExists": "database", "assertCollectionExists": "collection",
           "assertIndexExists": "collection"}


def inspect(file, test, located, fields):
    objects = {"testRunner": "testRunner"}
    exceptions = []
    matches = 0

    def add(name, kind):
        if type(name) is not str or not name or name in objects:
            raise ValueError(f"invalid or duplicate unified entity {name!r}")
        objects[name] = kind

    def lookup(name, expected=None):
        if type(name) is not str or name not in objects or (expected is not None and objects[name] != expected):
            raise ValueError(f"missing or mistyped unified entity {name!r}, expected {expected}")
        return objects[name]

    def match(expected):
        nonlocal matches
        if type(expected) is list:
            for child in expected:
                match(child)
        elif type(expected) is dict:
            for key, child in expected.items():
                if key == "$$sessionLsid":
                    lookup(child, "session")
                    matches += 1
                elif key == "$$matchesEntity":
                    if lookup(child) not in ("timestamp", "bson"):
                        raise ValueError("expected saved unified BSON value")
                    matches += 1
                else:
                    match(child)

    def define(entries):
        if type(entries) is not list:
            raise ValueError("invalid unified declarations")
        for entry in entries:
            shape(entry, fields["entity"], "entity")
            if len(entry) != 1:
                raise ValueError("expected one unified entity tag")
            (kind, options), = entry.items()
            shape(options, fields["entity"]["properties"][kind], kind)
            for owner in ("client", "database"):
                if owner in options:
                    lookup(options[owner], owner)
            if kind == "clientEncryption":
                lookup(options["clientEncryptionOpts"].get("keyVaultClient"), "client")
            if kind == "session" and "snapshotTime" in options.get("sessionOptions", {}):
                lookup(options["sessionOptions"]["snapshotTime"], "timestamp")
            if "serverApi" in options:
                shape(options["serverApi"], fields["serverApi"], "server API")
                if options["serverApi"]["version"] != "1":
                    raise ValueError("unreviewed unified server API")
            add(options["id"], kind)
            for events in options.get("storeEventsAsEntities", []):
                add(events["id"], "events")

    define(file.get("createEntities", []))
    for path, operation in located:
        name, target = operation["name"], operation["object"]
        kind = lookup(target)
        if name not in OPERATIONS.get(kind, "").split():
            if CATALOG.get(name) != kind:
                raise ValueError(f"unreviewed unified receiver {kind} for {name}")
            exceptions.append({"path": path + "/object", "operation": name, "object": target,
                               "type": kind, "expected": "testRunner"})
        args = operation.get("arguments", {})
        if type(args) is not dict:
            raise ValueError("invalid unified arguments")
        for key, expected in REFERENCES.items():
            if key in args:
                lookup(args[key], expected)
        match(operation.get("expectResult"))
        match(operation.get("expectError"))
        if name == "createEntities":
            define(args["entities"])
        if name == "recordTopologyDescription":
            add(args["id"], "topology")
        if "saveResultAsEntity" in operation:
            if name not in RESULTS:
                raise ValueError("unreviewed saved result " + name)
            add(operation["saveResultAsEntity"], RESULTS[name])
    for key in ("expectEvents", "expectLogMessages", "expectTracingMessages"):
        for group in test.get(key, []):
            lookup(group["client"], "client")
            match(group)
    match(test.get("outcome"))
    result = {"entityCount": len(objects) - 1}
    if matches:
        result["entityMatches"] = matches
    if exceptions:
        result["receiverDifferences"] = exceptions
    return result
