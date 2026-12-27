"""Audit individual assertion sites in the pinned Unified Test Format.

Only a reviewed mapping to the source extractor can close an assertion.
A history name, an operation name or a successful execution is insufficient.
"""

from collections import Counter
import re


STATES = ("modeled", "partial", "open", "gated", "ignored")
OPERATION = ("success", "result", "error", "ignored")
KINDS = (*OPERATION, "eventGroups", "events", "expectLogMessages", "messages", "expectTracingMessages", "outcome")
GROUPS = {"eventGroups": "expectEvents", "expectLogMessages": "expectLogMessages",
          "expectTracingMessages": "expectTracingMessages", "outcome": "outcome"}
CHILDREN = {"events": ("expectEvents", "eventGroups"), "messages": ("expectLogMessages", "expectLogMessages")}
OP_KEYS = {"result": "expectResult", "error": "expectError", "ignored": "ignoreResultAndError"}
OP_PATH = r"/operations/(?:0|[1-9][0-9]*)(?:/arguments/(?:operation|callback/(?:0|[1-9][0-9]*)))*"


def disposition(row, site):
    """Return the strongest reviewed source claim for this location."""
    kind, subject = site["kind"], site["subject"]
    if kind == "ignored":
        return "ignored", None
    if row["gate"] != "candidate" and not row.get("history"):
        return "gated", None
    if not row.get("history"):
        return "open", None
    import published_auth_retries
    if row.get("suite") in published_auth_retries.SUITES:
        return published_auth_retries.disposition(row, site)
    import published_auth_monitor
    if published_auth_monitor.selected(row):
        return published_auth_monitor.disposition(row, site)
    import published_balance
    if row.get("suite") in published_balance.FILES:
        return published_balance.disposition(row, site)
    import published_balanced_logs
    if published_balanced_logs.selected(row):
        return published_balanced_logs.disposition(row, site)
    import published_vault
    if row.get("suite") in published_vault.FILES:
        return published_vault.disposition(row, site)
    import published_explicit
    if published_explicit.selected(row):
        return published_explicit.disposition(row, site)
    import published_vault_writes
    if published_vault_writes.selected(row):
        return published_vault_writes.disposition(row, site)
    import published_oidc
    if published_oidc.selected(row):
        return published_oidc.disposition(row, site)
    import published_queryable
    if published_queryable.selected(row):
        return published_queryable.disposition(row, site)
    if "publicHelper" in row and site["path"] in row["publicHelper"]["paths"]:
        import helper_links
        if (kind, subject) != helper_links.selected(row)[site["path"]]:
            raise ValueError("wrong operation for public helper")
        return "modeled", "publicHelper"
    if "serverFault" in row and site["path"] == row["serverFault"]["path"]:
        import native_links
        if row["serverFault"] != native_links.binding(row) or (kind, subject) != ("success", native_links.operation(row)):
            raise ValueError("unverified server control operation")
        return "modeled", "serverInstallation"
    if "poolFault" in row and site["path"] in row["poolFault"]["paths"]:
        import published_pool_events
        installed = published_pool_events.installed().get((row["suite"], row["testIndex"]))
        if (installed is None or (kind, subject) != ("success", "failPoint")
                or row["poolFault"] != published_pool_events.installation(row, installed)):
            raise ValueError("unverified pool control operation")
        return "modeled", "serverInstallation"
    if "poolObserver" in row and site["path"] in row["poolObserver"]["paths"]:
        import pool_links
        expected = pool_links.selected(row)[site["path"]]
        shape = {k: v for k, v in site.items() if k not in ("path", "status", "basis", "observerHistory")}
        pool_links.exact(shape, expected)
        return "modeled", "driverLogs" if kind in ("expectLogMessages", "messages") else "poolEvents"
    family = row["suite"].split("/")[0]
    audited = row.get("checked", [])
    event = kind in ("events", "eventGroups")

    def evidence(name, *, partial=False):
        if name not in audited:
            raise ValueError(f"unverified assertion {name} in {row['suite']}")
        return ("partial" if partial else "modeled"), name

    if family == "crud":
        return crud_disposition(site, audited, evidence)
    if row["suite"] == "unified/assertNumberConnectionsCheckedOut.json":
        if kind == "success" and subject == "assertNumberConnectionsCheckedOut":
            return evidence("noConnection", partial=True)
        return "open", None
    if row["suite"] == "unified/observeSensitiveCommands.json":
        if event:
            return evidence("commandEvents")
        if kind == "success" and subject == "runCommand":
            return evidence("operationStatus")
        return "open", None
    if row["suite"] == "unified/poc-crud.json":
        if event:
            return evidence("noEvents" if subject == "client0" and "noEvents" in audited else "startedFields")
        if kind == "outcome":
            return evidence("finalDocuments")
        if kind == "error":
            return evidence({"insertMany": "partialCounts", "replaceOne": "clientFailure"}[subject])
        if kind == "result":
            return evidence({"aggregate": "projectedRows", "bulkWrite": "resultCounts"}[subject])
        if kind == "success" and subject == "aggregate":
            return evidence("operationStatus")
        return "open", None
    if row["suite"] == "unified/poc-transactions.json":
        if event:
            return evidence("commandEvents")
        if kind == "error" and subject == "updateOne":
            return evidence("clientValidation")
        if kind == "success":
            return evidence(subject)
        return "open", None
    if row["suite"] == "unified/poc-sessions.json":
        if event:
            return evidence("commandEvents")
        if kind == "outcome":
            return evidence("finalDocuments")
        if kind == "success" and subject == "failPoint":
            return evidence("faultPlacement", partial=True)
        if kind in ("success", "result"):
            return evidence(subject)
        return "open", None
    if row["suite"] == "unified/poc-transactions-convenient-api.json":
        if event:
            return evidence("commandEvents")
        if kind == "success" and subject == "withTransaction":
            return evidence("callbackStatus")
        if kind == "result" and subject == "insertOne":
            return evidence("insertResult")
        if kind == "outcome":
            return evidence("finalDocuments")
        return "open", None
    if row["suite"] == "unified/poc-gridfs.json":
        if kind == "outcome":
            return evidence(subject)
        if kind == "success" and subject == "delete":
            return evidence("bucketDelete")
        if kind == "error" and subject == "download":
            return evidence("missingFile" if "missingFile" in audited else "missingChunk")
        if kind == "result":
            return evidence({"download": "downloadBytes", "upload": "generatedId",
                             "deleteOne": "deletedCount", "find": "uploadedDocuments"}[subject])
        return "open", None
    if row["suite"] == "unified/poc-retryable-reads.json":
        if event:
            return evidence("commandEvents")
        if kind == "success" and subject == "failPoint":
            return evidence("faultPlacement", partial=True)
        if kind in ("success", "result", "error"):
            return evidence({"success": "operationStatus", "result": "rows", "error": "readError"}[kind])
    if family == "unified" and row["suite"] not in (
            "unified/poc-transactions-mongos-pin-auto.json", "unified/poc-retryable-writes.json",
            "unified/poc-change-streams.json"):
        if kind == "error" and subject == "find":
            return evidence("operationError")
        if kind == "success" and subject in ("createFindCursor", "close"):
            return evidence(subject)
        if kind == "result" and subject == "iterateUntilDocumentOrError":
            return evidence("rows")
        if event and site.get("channel") == "command":
            return evidence("commandEvents")
        if kind == "success" and subject == "insertOne":
            return evidence("operationStatus")
        if kind == "result" and subject in ("find", "distinct"):
            return evidence("rows" if subject == "find" else "values")
        return "open", None
    if family == "server_discovery_and_monitoring" and row["history"].startswith("pool-events-"):
        if event:
            return evidence(site["channel"])
        if kind == "outcome":
            return evidence("readback")
        if kind == "success" and subject == "failPoint":
            return evidence("faultPlacement", partial=True)
        if kind in ("success", "error"):
            return evidence(subject)
        return "open", None
    if family == "server_discovery_and_monitoring" and "waitForPrimaryChange" in audited:
        if event:
            return evidence("commandEvents")
        if kind == "outcome":
            return evidence("readback")
        if kind == "success" and subject != "assertEventCount":
            return evidence(subject)
        return "open", None
    if (row["suite"].startswith("server_discovery_and_monitoring/unified/hello-")
            or (family == "server_discovery_and_monitoring"
                and {"applicationError", "handshakeLabels", "shutdownError", "cancelledBeforeRetry",
                     "checkoutStarts"}.intersection(audited))
            or row["suite"] == "server_discovery_and_monitoring/unified/connectTimeoutMS.json"):
        if event:
            if "commandEvents" not in audited:
                return "open", None
            return evidence("commandEvents")
        if kind == "error" and "shutdownError" in audited and subject in ("find", "insertOne"):
            return evidence("shutdownError")
        if kind == "result" and subject == "insertOne":
            return evidence("insertedId")
        if kind == "error" and subject in ("find", "insertMany"):
            return evidence("handshakeLabels" if "handshakeLabels" in audited else "applicationError")
        if kind == "outcome":
            return evidence("readback")
        if kind == "success" and subject in ("waitForEvent", "assertEventCount"):
            position = site["path"].split("/")[-1]
            if "unobservedPoolAt" + position in audited:
                return "open", None
            if "poolClearAt" + position in audited:
                return evidence("socketIdentity", partial=True)
            return evidence("unknownCount" if subject == "assertEventCount" else "waitForEvent")
        if kind == "success" and subject in ("createEntities", "insertMany", "insertOne", "wait",
                                              "runOnThread", "waitForThread"):
            return evidence(subject)
        if kind == "success" and subject == "failPoint":
            return evidence("faultPlacement", partial=True)
    if row["suite"].startswith("server_discovery_and_monitoring/unified/logging-"):
        if kind == "success" and subject in ("createEntities", "waitForEvent", "close"):
            return evidence(subject)
        if kind == "success" and subject == "failPoint":
            return evidence("faultPlacement", partial=True)
        if kind in ("expectLogMessages", "messages"):
            incomplete = [a for a in audited if a.startswith("connectionIdPresence")]
            if kind == "messages":
                incomplete = [a for a in incomplete if a == "connectionIdPresence" + site["path"].split("/")[-1]]
            if incomplete:
                evidence("topologyLogs")
                return evidence(incomplete[0], partial=True)
            return evidence("topologyLogs")
    if row["suite"] == "server_discovery_and_monitoring/unified/serverMonitoringMode.json":
        if event:
            return evidence("heartbeatEvents")
        if kind == "success" and subject in ("createEntities", "waitForEvent", "wait", "assertEventCount"):
            return evidence(subject)
        if kind == "result" and subject == "runCommand":
            return evidence("commandResult")
    if family == "server_discovery_and_monitoring" and row["suite"].endswith("-emit-topology-changed-before-close.json"):
        if kind == "success" and subject in ("createEntities", "waitForEvent", "close"):
            return evidence(subject)
        if event:
            return evidence("topologyEvents")
    if row["suite"] == "load_balancers/non-lb-connection-establishment.json" and subject == "runCommand":
        if kind in ("success", "error"):
            return evidence("errorContains" if kind == "error" else "operationStatus")
    if family == "backpressure":
        if event:
            if site["channel"] == "cmap":
                return "open", None
            return evidence("commandEvents")
        if kind == "result" and subject == "find":
            return evidence("continuedRows")
        if kind == "success" and subject == "failPoint":
            return evidence("faultPlacement", partial=True)
        if kind == "success" and subject == "createIndex" and "indexSetup" in audited:
            return evidence("indexSetup")
        if kind in ("success", "error"):
            if subject == "createChangeStream":
                evidence("streamStatus")
            return evidence("operationSuccess" if kind == "success" else "serverError",
                            partial=subject in ("findOne", "listIndexNames", "dropIndexes"))
    if (family == "retryable_writes" or row["suite"] == "unified/poc-retryable-writes.json") and (
            row["history"].startswith("driver-published_retry_")):
        if event:
            return evidence("commandEvents")
        if kind == "success" and subject == "failPoint":
            return evidence("faultPlacement" if "faultPlacement" in audited else "connectionLoss", partial=True)
        if kind in ("success", "result", "error", "outcome"):
            return evidence({"success": "writeSuccess", "result": "writeResult",
                             "error": "writeError", "outcome": "finalDocuments"}[kind])
    if row["suite"].startswith("read_write_concern/write-concern-errors/"):
        if kind == "success" and subject == "failPoint":
            return evidence("injectConcern", partial=True)
        if kind == "error" and row["suite"].endswith("/gridfs.json"):
            if subject == "upload":
                return evidence("streamStatus")
            if subject == "delete":
                return evidence("bucketDelete")
            return evidence("fileCommands", partial=True)
        if kind == "error" and subject == "mapReduce":
            return evidence("mapWriteCommand", partial=True)
        if kind == "success" and subject in ("dropCollection", "createIndex"):
            return evidence("catalogSetup")
        if kind == "error" and subject == "dropIndexes":
            evidence("concernCode")
            return evidence("wildcardConcern", partial=True)
        if kind == "error":
            return evidence({"bulkWrite": "bulkFailed", "clientBulkWrite": "bulkConcernList",
                             "insertMany": "insertManyFailed"}.get(subject, "concernCode"))
    if row["suite"].startswith("retryable_reads/unified/gridfs-download"):
        if event:
            return evidence("commandEvents")
        if kind == "success" and subject in ("failPoint", "createEntities"):
            return evidence("interceptFind" if subject == "failPoint" else "retryDisabled", partial=True)
        if kind in ("error", "result"):
            named = subject == "downloadByName"
            suffix = "Error" if kind == "error" else "Bytes"
            return evidence(("composed" if named else "download") + suffix, partial=named)
    if row["suite"] in ("transactions/unified/mongos-pin-auto.json", "unified/poc-transactions-mongos-pin-auto.json"):
        if event:
            return evidence("commandEvents")
        if kind == "outcome":
            return evidence("finalDocuments")
        if kind == "result":
            return evidence("insertResult")
        if kind == "error":
            if "monitoredCodeName" in audited:
                evidence("monitoredCodeName")
            return evidence("statementLabels", partial="monitoredCodeName" in audited)
        if kind == "success":
            if subject == "targetedFailPoint":
                return evidence("targetedFault", partial=True)
            if subject in ("assertSessionPinned", "assertSessionUnpinned"):
                return evidence("sessionOwner")
            return evidence("operationStatus")
    if row["suite"] == "transactions/unified/mongos-unpin.json" and kind in ("success", "error"):
        if kind == "error":
            return evidence("commitError")
        if subject == "targetedFailPoint":
            return evidence("targetedFault", partial=True)
        if subject in ("assertSessionPinned", "assertSessionUnpinned"):
            return evidence("sessionOwner")
        return evidence("operationStatus")
    if row["suite"].startswith("transactions/unified/backpressure-retryable-"):
        if event:
            return evidence("commandEvents")
        if kind == "success" and subject == "failPoint":
            return evidence("faultPlacement", partial=True)
        if kind in ("success", "error", "result", "outcome"):
            return evidence({"success": "operationStatus", "error": "operationError",
                             "result": "insertResult", "outcome": "finalDocuments"}[kind])
    if (row["suite"] == "transactions/unified/do-not-retry-read-in-transaction.json"
            or row["suite"] == "transactions/unified/retryable-writes.json" and row["testIndex"] == 1):
        if kind == "success" and subject == "failPoint":
            return evidence("closeRequest", partial=True)
        if event:
            return evidence("commandEvents")
        if kind in ("success", "error", "outcome"):
            return evidence({"success": "operationStatus", "error": "transientLabel", "outcome": "finalDocuments"}[kind])
    if (row["suite"] == "transactions/unified/client-bulkWrite.json"
            or row["suite"] == "transactions/unified/retryable-writes.json" and row["testIndex"] == 0):
        if event:
            return evidence("commandEvents")
        if kind == "error" and subject == "clientBulkWrite":
            return evidence("concernConflict")
        if kind in ("success", "result", "outcome"):
            return evidence({"success": "operationStatus", "result": "writeResults", "outcome": "finalDocuments"}[kind])
    if row["suite"] == "transactions/unified/commit.json":
        if event:
            return evidence("commandEvents")
        if kind == "error":
            return evidence("labelOmissions" if "labelOmissions" in audited else "invalidState")
        if kind in ("success", "result", "outcome"):
            return evidence({"success": "operationStatus", "result": "insertResult", "outcome": "finalDocuments"}[kind])
    if row["suite"] in ("sessions/unified/implicit-sessions-default-causal-consistency.json",
                        "retryable_reads/unified/exceededTimeLimit.json",
                        "retryable_reads/unified/readConcernMajorityNotAvailableYet.json"):
        if kind == "success" and subject == "failPoint":
            return evidence("peerError", partial=True)
        if kind == "result" and subject == "find":
            return evidence("rows")
        if event:
            return evidence("commandEvents")
    if row["suite"] in ("sessions/unified/snapshot-sessions-not-supported-server-error.json",
                        "sessions/unified/snapshot-sessions-unsupported-ops.json"):
        if kind == "error":
            return evidence("serverError")
        if event:
            return evidence("commandEvents")
    if row["suite"] == "sessions/unified/snapshot-sessions.json":
        if event:
            return evidence("commandEvents")
        if kind == "result":
            label = "publishedOrder/" + site["path"].split("/")[4]
            if label in audited:
                return evidence(label)
        if kind in OPERATION:
            return evidence({"result": "results", "error": "transactionError", "success": "operationStatus"}[kind])
    if family == "versioned_api":
        if event:
            return evidence("started")
        if kind in OPERATION:
            return evidence("operationStatus" if kind == "success" else kind)
    if row["suite"] in ("unified/poc-change-streams.json",
                        "change_streams/unified/change-streams-pre_and_post_images.json",
                        "change_streams/unified/change-streams.json",
                        "change_streams/unified/change-streams-errors.json",
                        "change_streams/unified/change-streams-disambiguatedPaths.json",
                        "change_streams/unified/change-streams-showExpandedEvents.json",
                        "change_streams/unified/change-streams-resume-allowlist.json",
                        "change_streams/unified/change-streams-resume-errorLabels.json",
                        "change_streams/unified/change-streams-clusterTime.json"):
        if event:
            return evidence("startedFields")
        if kind == "success" and subject == "failPoint":
            return evidence("getMoreFault", partial=True)
        if kind == "success":
            return evidence("operationStatus")
        if kind == "error" and subject == "createChangeStream":
            return evidence("serverError")
        if subject == "iterateUntilDocumentOrError":
            return evidence("serverError" if kind == "error" else "resultFields")
    if family == "causal_consistency":
        if event:
            return evidence("commandEvents")
        if kind == "result":
            return evidence("results")
        if kind == "success":
            if subject == "dropIndexes":
                return evidence("wildcardCommandOnly", partial=True)
            return evidence("operationStatus")
    if family == "gridfs":
        if event:
            return evidence("commandEvents")
        if kind == "outcome":
            return evidence(subject)
        if subject == "rename":
            return evidence("renameUpdateOnly", partial=True)
        if kind in OPERATION:
            return evidence({"success": "bucketCall", "result": "downloadBytes", "error": "missingFile"}[kind])
    if family == "collection-management":
        if event:
            return evidence("commandEvents")
        if kind == "error":
            return evidence("errorResponse" if subject == "modifyCollection" else "serverErrors")
        if kind == "success":
            return evidence("collectionExists" if subject == "assertCollectionExists" else "operationStatus")
        if kind == "result":
            return evidence("rows")
    if family == "index-management":
        if event:
            return evidence("commandEvents")
        if kind == "error":
            return evidence("errorContains" if "errorContains" in audited else "error")
    if family == "mongodb-handshake":
        if event:
            if site["channel"] == "cmap":
                return evidence("singleSocket", partial=True)
            return evidence("commandEvents")
        if kind in ("success", "result"):
            return evidence("commandResults")
    if row["suite"].startswith("server_selection/logging/"):
        if kind in ("expectLogMessages", "messages"):
            return evidence("selectionLogs")
        if kind == "success" and subject == "failPoint":
            return evidence("faultPlacement", partial=True)
        if kind == "success" and subject == "waitForEvent":
            return evidence("descriptionChanged")
        if kind in ("success", "error"):
            return evidence("operationStatus")
    if row["suite"].startswith("command-logging-and-monitoring/logging/"):
        if kind in ("expectLogMessages", "messages"):
            if "optionalDriverId" in audited:
                evidence("commandLogs")
                return evidence("optionalDriverId", partial=True)
            return evidence("commandLogs")
        if kind == "success" and subject == "failPoint":
            return evidence("faultPlacement", partial=True)
        if kind == "success" and subject == "waitForEvent":
            if "connectionUse" in audited:
                return evidence("connectionUse", partial=True)
            return evidence("descriptionChanged")
        if kind in ("success", "error"):
            return evidence("operationStatus")
        if kind == "result" and subject == "find":
            return evidence("rows")
    if family == "command_monitoring" or row["suite"].startswith("command-logging-and-monitoring/monitoring/"):
        if event:
            return evidence("commandEvents")
        if kind == "result" and subject in ("find", "clientBulkWrite"):
            return evidence("rows" if subject == "find" else "unacknowledgedResult")
        if kind in ("success", "error"):
            if "operationStatus" in audited:
                return evidence("operationStatus")
            return evidence("writeConcernError", partial=subject == "failPoint")
    # Families with case-level evidence await individual assertion review.
    return "open", None


def crud_disposition(site, audited, evidence):
    kind, subject = site["kind"], site["subject"]
    if kind == "success":
        if subject == "failPoint":
            # The peer supplies the configured fault. It cannot attest to
            # the administrative operation that installs a server failpoint.
            label = next(k for k in ("oneCountCommand", "writeConcernError", "errorCode") if k in audited)
            return evidence(label, partial=True)
        if subject == "dropCollection":
            return evidence("viewDropped")
        if subject == "createCollection":
            return evidence("viewCreated")
        return evidence("operationStatus")
    if kind == "outcome":
        if "publishedChoice" in audited:
            evidence("finalDocuments")
            return evidence("publishedChoice")
        return evidence("finalDocuments")
    if kind == "result":
        if "publishedChoice" in audited:
            evidence("resultCounts")
            evidence("resultIdentifiers")
            return evidence("publishedChoice")
        if "resultIdentifiers" in audited:
            evidence("resultCounts")
            return evidence("resultIdentifiers")
        for label in ("beforeImage", "optionalIdentifiers", "countResult", "projectedRows", "resultCounts",
                      "resultFields", "unacknowledged"):
            if label in audited:
                return evidence(label)
    if kind == "error":
        if "writeErrors" in audited:
            evidence("partialResult")
            return evidence("writeErrors")
        if "writeConcernError" in audited:
            evidence("insertedResult")
            return evidence("writeConcernError")
        for label in ("errorResponse", "errorReply", "errorCode", "driverFailure", "clientFailure",
                      "serverFailure", "partialResult", "isError"):
            if label in audited:
                return evidence(label)
    if kind in ("events", "eventGroups"):
        if "viewDropped" in audited:
            if kind == "eventGroups":
                evidence("viewDropped")
                evidence("viewCreated")
                return evidence("countStartedFields")
            if site["path"].endswith("/events/0"):
                return evidence("viewDropped")
            if site["path"].endswith("/events/1"):
                return evidence("viewCreated")
        if kind == "eventGroups" and "replyFields" in audited:
            evidence("startedFields")
            return evidence("replyFields")
        if subject == "commandSucceededEvent":
            return evidence("replyFields")
        for label in ("countStartedFields", "oneCountCommand", "noEvents", "startedFields"):
            if label in audited:
                return evidence(label)
    return "open", None


def installation(row):
    import published_oidc
    if published_oidc.selected(row):
        return published_oidc.linked(row).name
    import published_vault_writes
    if published_vault_writes.installed(row):
        return published_vault_writes.linked(row)
    import published_auth_retries
    if row.get("suite") in published_auth_retries.SUITES:
        return published_auth_retries.linked(row).name
    import published_auth_monitor
    if published_auth_monitor.selected(row):
        return published_auth_monitor.linked(row).name
    import published_balance
    if row.get("suite") in published_balance.FILES:
        return published_balance.linked(row).name
    return row.get("serverFault", row.get("poolFault"))["history"]


def extract(row, test, located):
    sites = []
    root = f"/tests/{row['testIndex']}"

    def add(kind, relative, subject, **details):
        site = {"path": root + relative, "kind": kind, "subject": subject, **details}
        state, audit = disposition(row, site)
        site["status"] = state
        if audit is not None:
            site["basis"] = audit
        if audit in ("poolEvents", "driverLogs"):
            site["observerHistory"] = row["poolObserver"]["history"]
        if audit == "publicHelper":
            site["helperHistory"] = row["publicHelper"]["history"]
        if audit == "serverInstallation":
            site["serverHistory"] = installation(row)
        sites.append(site)

    for path, operation in located:
        explicit = [kind for kind, field in OP_KEYS.items() if field in operation
                    and (kind != "ignored" or operation[field])]
        if len(explicit) > 1 or (explicit and explicit[0] != "result" and "saveResultAsEntity" in operation):
            raise ValueError("conflicting unified operation expectations")
        kind = explicit[0] if explicit else "success"
        suffix = "/" + OP_KEYS[kind] if explicit else ""
        add(kind, path + suffix, operation["name"])
    for i, group in enumerate(test.get("expectEvents", [])):
        path = f"/expectEvents/{i}"
        channel = group.get("eventType", "command")
        add("eventGroups", path, group["client"], channel=channel,
            count=len(group["events"]), ignoreExtra=group.get("ignoreExtraEvents", False))
        for j, raw in enumerate(group["events"]):
            name, = raw
            add("events", f"{path}/events/{j}", name, channel=channel)
    for i, group in enumerate(test.get("expectLogMessages", [])):
        path = f"/expectLogMessages/{i}"
        add("expectLogMessages", path, group["client"], count=len(group["messages"]),
            ignoreExtra=group.get("ignoreExtraMessages", False))
        for j, raw in enumerate(group["messages"]):
            add("messages", f"{path}/messages/{j}", raw["component"])
    if "expectTracingMessages" in test:
        raise ValueError("trace assertions require an explicit site mapping")
    for i, outcome in enumerate(test.get("outcome", [])):
        add("outcome", f"/outcome/{i}", outcome["collectionName"], database=outcome["databaseName"])
    return {"suite": row["suite"], "testIndex": row["testIndex"], "sites": sites}


def check_case(row, entry):
    sites = entry["sites"]
    if (type(entry["testIndex"]) is not int or entry["testIndex"] != row["testIndex"]
            or entry["suite"] != row["suite"]):
        raise ValueError("invalid assertion case identity")
    if Counter(s["kind"] for s in sites) != Counter(row["expectations"]):
        raise ValueError("assertion counts disagree with case")
    if [s["subject"] for s in sites if s["kind"] in OPERATION] != row["operations"]:
        raise ValueError("operation order disagrees with assertion index")
    root = f"/tests/{row['testIndex']}"
    paths, children = set(), {}
    positions = Counter()
    parents = {}
    for site in sites:
        path, kind = site["path"], site["kind"]
        if not isinstance(site["subject"], str) or not site["subject"]:
            raise ValueError("invalid assertion subject")
        if kind in ("events", "eventGroups"):
            if site.get("channel") not in ("command", "cmap", "sdam"):
                raise ValueError("invalid observer channel")
        elif "channel" in site:
            raise ValueError("unexpected observer channel")
        if path in paths:
            raise ValueError("duplicate assertion path")
        paths.add(path)
        if kind in OPERATION:
            suffix = "/" + OP_KEYS[kind] if kind in OP_KEYS else ""
            if not re.fullmatch(root + OP_PATH + suffix, path):
                raise ValueError("invalid operation assertion path")
            operation = path.removesuffix(suffix)
            parent, _, slot = operation.rpartition("/")
            if parent.endswith("/arguments"):
                if parents.get(parent.removesuffix("/arguments")) != "runOnThread":
                    raise ValueError("nested operation outside thread")
            else:
                if parent.endswith("/arguments/callback") and (
                        parents.get(parent.removesuffix("/arguments/callback")) != "withTransaction"):
                    raise ValueError("nested operation outside callback")
                if int(slot) != positions[parent]:
                    raise ValueError("unexpected operation index")
                positions[parent] += 1
            parents[operation] = site["subject"]
        elif kind in GROUPS:
            if path != f"{root}/{GROUPS[kind]}/{positions[kind]}":
                raise ValueError("invalid group assertion path")
            positions[kind] += 1
            for child, (_, parent) in CHILDREN.items():
                if parent == kind:
                    if type(site["count"]) is not int or site["count"] < 0 or type(site["ignoreExtra"]) is not bool:
                        raise ValueError("invalid assertion group bounds")
                    if site["count"] > len(sites):
                        raise ValueError("assertion group exceeds case length")
                    children.update({f"{path}/{child}/{i}": site.get("channel") for i in range(site["count"])})
        elif kind in CHILDREN:
            parent = path.rsplit("/", 1)[0]
            if path not in children or f"/{kind}/" not in path or path != f"{parent}/{positions[parent]}":
                raise ValueError("unexpected assertion group member")
            positions[parent] += 1
            if children.pop(path) != site.get("channel"):
                raise ValueError("mismatched observer channel")
        else:
            raise ValueError("unknown assertion kind")
        expected, audit = disposition(row, site)
        if site["status"] != expected or site.get("basis") != audit:
            raise ValueError("assertion status without matching source audit")
        if audit in ("poolEvents", "driverLogs"):
            if site.get("observerHistory") != row["poolObserver"]["history"]:
                raise ValueError("missing public CMAP witness")
        elif "observerHistory" in site:
            raise ValueError("unexpected public CMAP witness")
        if audit == "publicHelper":
            if site.get("helperHistory") != row["publicHelper"]["history"]:
                raise ValueError("missing public helper witness")
        elif "helperHistory" in site:
            raise ValueError("unexpected public helper witness")
        if audit == "serverInstallation":
            if site.get("serverHistory") != installation(row):
                raise ValueError("missing server installation witness")
        elif "serverHistory" in site:
            raise ValueError("unexpected server installation witness")
    if "serverFault" in row and row["serverFault"]["path"] not in paths:
        raise ValueError("missing server control operation")
    if "poolFault" in row and ("serverFault" in row or not set(row["poolFault"]["paths"]).issubset(paths)):
        raise ValueError("missing or ambiguous pool control operation")
    if "publicHelper" in row:
        import helper_links
        if not set(helper_links.selected(row)).issubset(paths):
            raise ValueError("unaccounted public helper witness")
    if "poolObserver" in row:
        import pool_links
        if not set(pool_links.selected(row)).issubset(paths):
            raise ValueError("unaccounted public CMAP witness")
    if children:
        raise ValueError("missing assertion group member")


def summarize(rows, entries):
    totals, kinds, families = Counter(), {}, {}
    seen = set()
    for row, entry in zip(rows, entries, strict=True):
        key = row["suite"], row["testIndex"]
        if key in seen or key != (entry["suite"], entry["testIndex"]):
            raise ValueError("duplicate or misaligned assertion index")
        seen.add(key)
        check_case(row, entry)
        group = families.setdefault(key[0].split("/")[0], Counter())
        for site in entry["sites"]:
            state = site["status"]
            totals[state] += 1
            group[state] += 1
            kinds.setdefault(site["kind"], Counter())[state] += 1
    return {"total": dict(totals), "byKind": {k: dict(kinds[k]) for k in KINDS if k in kinds},
            "byFamily": {k: dict(v) for k, v in sorted(families.items())}}
