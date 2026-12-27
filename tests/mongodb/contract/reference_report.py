"""Reconcile frozen histories against MongoDB and private driver evidence only."""

from collections import Counter, defaultdict
from datetime import datetime
import json
from pathlib import Path
import re

import assertion_evidence
import assertion_difference
import command_evidence
import contract
import contract_export
import driver_model
import driver_tail
import peer_calls
from mongo80 import await_commit, maintenance, partition_source, replica
from mongo80.client import PublishedCall
import pool_observations
import reply_observations
import transaction_observations
import rule_evidence
import selection_target
from unexamined import unexamined, withheld_reviews
import window_target
import lag_target
import heartbeat_target
import timeout_target
import timeout_vault_target
import timeout_tailable_target
import catalog_deadline_target
import read_deadline_target
import budget_target
import session_budget_target
import queue_target
import lifetime_target
import logical_end_target
import monitor_budget_target
import socket_budget_target
import search_helper_target
import pool_logging_target
import cmap_target
import srv_validator_target
import srv_rescan_target
import retry_origin_target
import waiter_target
import establishment_target
import cooldown_target
import foreground_target
import overload_option_target
import prewrite_target
import service_cert_target
import reply_sections_target
import preparation_target
import identity_target
import ocsp_target
import staple_target
import reconnect_target
import kmip_target
import automatic_target
import oidc_files_target
import oidc_providers_target
import aws_target
import aws_refresh_target
import trace_evidence
import sfp_target
import retry_budget_target
import timeout_stream_target
import timeout_gridfs_target
import timeout_transaction_target
import timeout_auth_target
import run
import sources
import targets


SERVER = ("all", "failpoints", "server-faults", "router-faults", "discovery-faults",
          "pool-faults", "pool-events", "driver-helpers", *contract.PRIVATE_SUITES, *contract.OBSERVER_SUITES)
SHA = re.compile("[0-9a-f]{64}")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def unique(pairs):
    result = {}
    for name, value in pairs:
        require(name not in result, f"duplicate report key {name}")
        result[name] = value
    return result


def scheduled():
    groups = {("mongodb", key): run.selected(key, None) for key in SERVER}
    for suite, cases in driver_model.select_suites("all").items():
        groups["driver-model", suite] = [p for _, p, _ in cases]
    return groups


def select(root, groups, hashes, version, harness):
    """Choose by time among complete selections, independent of success or failure."""
    wanted = {key: {p.name: hashes[p.name] for p in plans} for key, plans in groups.items()}
    latest = {}
    for target in ("mongodb", "driver-model"):
        for path in sorted((Path(root) / target).glob("*.json")):
            data = path.read_bytes()
            if version.encode() not in data or harness.encode() not in data:
                continue
            report = json.loads(data, object_pairs_hook=unique)
            key = target, report["suite"]
            if (key not in wanted or report["target"] != target or report["specSHA256"] != version
                    or report["harnessSHA256"] != harness or report["historySHA256"] != wanted[key]):
                continue
            stamp = datetime.fromisoformat(report["timeUTC"])
            require(stamp.tzinfo is not None, "report time needs a timezone")
            digest = sources.digest(data)
            if key in latest:
                last, other, _ = latest[key]
                require(last != stamp or digest == other, f"ambiguous reports for {key}")
                if last >= stamp:
                    continue
            latest[key] = stamp, digest, report
    require(latest.keys() == wanted.keys(), f"missing complete reports for {sorted(wanted.keys() - latest.keys())}")
    return {key: latest[key][1:] for key in groups}


def call_position(plan, position, after=0):
    require(type(position) is dict and set(position) == {"step", "api", "rules"}
            and type(position["step"]) is int and after < position["step"] <= len(plan.steps),
            "invalid private call position")
    n = position["step"]
    require(position == driver_tail.position(n, plan.steps[n - 1]), "misattributed private call")
    return n


def account_tail(plan, failure, n, calls, detail):
    remaining = len(plan.steps) - n
    if "postFailure" not in failure:
        calls["uncheckedAfterFailure"] += remaining
        detail["unexaminedTail"] = remaining
        return
    guard = driver_tail.condition(plan, n)
    tail = failure["postFailure"]
    require(guard is not None and type(tail) is dict and set(tail) <= {"condition", "mismatch"}
            and tail.get("condition") == guard.name, "invalid private continuation")
    detail["postFailure"] = dict(tail)
    if guard.missing_uri:
        require("mismatch" not in tail, "cannot check calls without a URI")
        calls["blockedByMissingURI"] += remaining
        detail["blockedByMissingURI"] = remaining
        return
    if "mismatch" in tail:
        other = call_position(plan, tail["mismatch"], after=n)
        calls["failed"] += 1
        remaining = len(plan.steps) - other
        matched = other - n - 1
    else:
        matched, remaining = remaining, 0
    calls["matched"] += matched
    calls["uncheckedAfterFailure"] += remaining
    detail["matchedAfterFailure"] = matched
    detail["unexaminedTail"] = remaining


def driver_summary(plans, report):
    index = {p.name: sorted({r for s in p.steps for r in s.rules}) for p in plans}
    passed = {name: v["rules"] for name, v in report["cases"].items()}
    failed = {f["case"]: f["rules"] for f in report["failures"]}
    require(len(index) == len(plans) and len(failed) == len(report["failures"])
            and not passed.keys() & failed.keys() and passed | failed == index,
            "missing, duplicated or misattributed driver result")
    failures = {f["case"]: f for f in report["failures"]}
    details = []
    calls = {"total": 0, "matched": 0, "failed": 0, "uncheckedAfterFailure": 0,
             "blockedByMissingURI": 0, "unattributed": 0}
    for plan in sorted(plans, key=lambda p: p.name):
        length = len(plan.steps)
        calls["total"] += length
        if plan.name in passed:
            entry = report["cases"][plan.name]
            count = entry.get("checkedCalls")
            require(type(count) is int and count == length
                    and not {"callMismatch", "peerMismatch", "postFailure", "peerCalls"}.intersection(entry),
                    "wrong completed driver call count")
            calls["matched"] += length
            continue
        failure = failures[plan.name]
        require("checkedCalls" not in failure, "driver failure claimed completed calls")
        detail = {"history": plan.name, "rules": failed[plan.name]}
        details.append(detail)
        require("peerCalls" not in failure or "peerMismatch" in failure, "private calls without a peer failure")
        if "peerMismatch" in failure:
            site = failure["peerMismatch"]
            require("callMismatch" not in failure and report.get("suite") in contract.DRIVER_SUITES
                    and type(site) is dict and set(site) == {"phase", "prior"} and type(site["prior"]) is int,
                    "invalid private peer position")
            events = sum(len(step.expect.fields["events"]) for step in plan.steps)
            phase, prior = site["phase"], site["prior"]
            require((phase == "handshake" and prior == 0) or (phase == "request" and 0 <= prior < events)
                    or (phase == "extra" and prior == events), "private peer position outside the script")
            detail["peerMismatch"] = site
            if "peerCalls" in failure:
                require("postFailure" not in failure, "unexpected continuation after a peer failure")
                item = failure["peerCalls"]
                peer_calls.valid(report["suite"], plan, site, item)
                calls["matched"] += item["matchedBefore"] + item["matchedCleanup"]
                calls["peerInterrupted"] = calls.get("peerInterrupted", 0) + 1
                detail["peerCalls"] = item
                continue
        if "callMismatch" not in failure:
            require("postFailure" not in failure, "private continuation without a call mismatch")
            # A malformed observation, peer failure or missing postcondition
            # cannot locate a single call. Do not infer a prefix from text.
            calls["unattributed"] += length
            continue
        position = failure["callMismatch"]
        n = call_position(plan, position)
        calls["matched"] += n - 1
        calls["failed"] += 1
        detail["callMismatch"] = position
        account_tail(plan, failure, n, calls, detail)
    require(calls["total"] == sum(v for k, v in calls.items() if k != "total"),
            "inconsistent private call evidence")
    return {"programs": len(index), "passed": len(passed), "failed": len(failed),
            "calls": calls, "failures": details}


def check_probes(observed, expected, label):
    for record in observed:
        require(type(record["matched"]) is bool, f"non-boolean {label} result")
    require([{k: v for k, v in r.items() if k != "matched"} for r in observed] == expected,
            f"incomplete or mismatched {label} results")
    return {"checked": len(expected), "matched": sum(r["matched"] for r in observed)}


def compaction_attempts(measured, observed):
    """Count application calls, with exactly one successful call per credited transition."""
    transitions = [(name, n, s) for name, n, s in observed if type(s) is maintenance.Transition]
    require(type(measured) is list and len(measured) == len(transitions), "missing compaction attempt count")
    for row, (name, n, step) in zip(measured, transitions, strict=True):
        require(type(row) is dict and set(row) == {"history", "step", "calls"}
                and row["history"] == name and type(row["step"]) is int and row["step"] == n
                and type(row["calls"]) is int and step.injected < row["calls"] <= step.retries + 1,
                "invalid compaction attempt count")
    return measured


def partition_window(measured, observed):
    """Require independent two-sided evidence for every restored partition."""
    restores = [name for name, _, step in observed if name in partition_source.NAMES
                and step.member_event == "restore"]
    require(type(measured) is list and len(restores) == len(measured) == len(set(restores)),
            "wrong partition observations")
    for name, row in zip(restores, measured):
        numbers = {"fromPrimary", "toPrimary"}
        if name == partition_source.NAME:
            numbers.update(("samples", "spanNS", "afterReleaseNS"))
        require(type(row) is dict and set(row) == numbers | {"history"} and row["history"] == name
                and all(type(row[key]) is int and row[key] > 0 for key in numbers),
                "unverified isolated link")
        if name == partition_source.NAME:
            require(row["samples"] == partition_source.SAMPLES + 1
                    and row["spanNS"] >= partition_source.INTERVAL * partition_source.SAMPLES * 10**9
                    and row["afterReleaseNS"] >= partition_source.AFTER_SECONDS * 10**9,
                    "unverified isolation interval")
    return measured


def await_window(measured, observed):
    """Only a completed, checked held getMore can supply timing evidence."""
    requests = [step for _, _, step in observed if "await.early" in step.rules]
    require(type(measured) is list and len(requests) == len(measured) <= 1, "wrong awaitData observations")
    if not measured:
        return []
    row, = measured
    require(type(row) is dict and set(row) == {"history", "beforeReleaseNS", "elapsedNS"}
            and row["history"] == await_commit.NAME, "invalid awaitData location")
    delay, total = row["beforeReleaseNS"], row["elapsedNS"]
    limit = requests[0].request["maxTimeMS"]
    require(type(delay) is int and type(total) is int and 0 <= delay <= total < limit * 1_000_000,
            "unverified awaitData deadline")
    return [{**row, "maxTimeMS": limit}]


def server_summary(plans, report, registry, sites=None, credits=None, *, skipped_histories=()):
    tasks = [p for _, group in run.deployments(plans) for p in group]
    total = sum(len(p.steps) for p in tasks)
    require(report["inapplicable"] == list(skipped_histories) and report["histories"] == len(tasks)
            and report["steps"] == total
            and report["additionalReplicaBootstraps"] == len(tasks) - len(plans)
            and report["deploymentHistories"] == dict(Counter(p.profile for p in tasks)), "wrong deployment schedule")
    index = {p.name: p for p in plans}
    failures = defaultdict(list)
    occurrences = Counter(p.name for p in tasks)
    continued = defaultdict(set)
    blocked = Counter(report["blocked"])
    clean, passed, pending, after, unstarted, rejected = 0, 0, 0, 0, 0, 0
    details = []
    for f in report["failures"]:
        name, n = f["history"], f["step"]
        require(name in index and index[name].profile == f["profile"] and type(n) is int, "unknown failure location")
        plan = index[name]
        timeout = f["type"] == "sync-source-timeout"
        mismatch = f["type"] == "pool-counter-mismatch"
        chaining = f["type"] == "chaining-mismatch"
        require(chaining == ("observedSource" in f), "wrong chaining failure type")
        if chaining:
            require(f.get("continued") is True and f["observedSource"] in ("requested secondary", "no source"),
                    "invalid disabled-request observation")
        require(mismatch == ("recoveryCounts" in f), "wrong pool recovery failure type")
        if mismatch:
            require(n == 1 and len(plan.steps) == 1, "wrong pool counter position")
            pool_observations.validate(plan.steps[0], name, f["recoveryCounts"], mismatch=True)
        require(timeout == ("syncSourceWindow" in f), "wrong sync source failure type")
        if timeout:
            window = f["syncSourceWindow"]
            require(run.sync_observation(plan, n) and type(window) is dict
                    and set(window) == {"elapsedMS", "polls", "last"}
                    and type(window["elapsedMS"]) is int and window["elapsedMS"] >= 30_000
                    and type(window["polls"]) is int and window["polls"] > 0
                    and window["last"] in ("none", "other secondary"), "invalid sync source window")
        if "continued" in f:
            require(f["continued"] is True and (f["type"] == "violation" or timeout or chaining)
                    and occurrences[name] == 1
                    and not failures[name] and n > max(continued[name], default=0)
                    and run.independent_tail(plan, n, sync_timeout=timeout, chaining=chaining),
                    "unverified continuation after a failure")
            continued[name].add(n)
        if "terminalReview" in f:
            require(f["terminalReview"] is True and "continued" not in f and f["type"] == "violation"
                    and occurrences[name] == 1 and not failures[name] and n > max(continued[name], default=0)
                    and run.terminal_review(plan, n), "unverified terminal comparison")
            # The request failed. Include its separate comparison in the
            # schedule without granting any credit for the primary step.
            continued[name].add(n)
        measured = "elapsedNS" in f
        if measured or (f.get("continued") and name == "failpoint_delay"):
            require(measured and f.get("continued") and name == "failpoint_delay" and
                    type(f["elapsedNS"]) is int and
                    0 <= f["elapsedNS"] < plan.steps[n - 1].elapsed.minimum * 1_000_000,
                    "invalid measured continuation")
        if f["type"] in ("startup", "shutdown"):
            require(n == 0 and not f["obligations"] and f["command"] is None, "misattributed process failure")
        else:
            require((timeout or mismatch or chaining or f["type"] in ("violation", "adapter-or-transport"))
                    and 0 <= n <= len(plan.steps),
                    "wrong failure type or position")
            step = plan.steps[max(0, n - 1)]
            require(step.command == f["command"] and list(step.rules) == f["obligations"],
                    "failure does not match the frozen step")
            if not f.get("continued") and not f.get("terminalReview"):
                failures[name].append(n)
        details.append({k: f[k] for k in ("history", "profile", "type", "step", "command", "obligations")})
        if "assertionMismatch" in f:
            require(f["type"] == "violation" and n == len(plan.steps) == 1 and not f.get("continued"),
                    "invalid assertion failure position")
            details[-1]["failedAssertionPaths"] = assertion_difference.failed_paths(plan, f["assertionMismatch"])
            details[-1]["assertionMismatch"] = f["assertionMismatch"]
        first = name == "driver-maintenance_auto" and f.get("continued") is True
        require(first == ("compactionBusy" in f), "wrong first-attempt compaction failure")
        if first:
            require(type(f["compactionBusy"]) is bool, "invalid first-attempt compaction result")
            details[-1]["compactionBusy"] = f["compactionBusy"]
        for cmd, key in (("commitReshardCollection", "commitCode"), ("abortReshardCollection", "abortCode")):
            missing = f.get("continued") is True and f["command"] == cmd
            require(missing == (key in f), "wrong missing-coordinator failure")
            if missing:
                require(type(f[key]) is int and f[key] == 339, "invalid missing-coordinator code")
                details[-1][key] = f[key]
        if f.get("continued"):
            details[-1]["continued"] = True
        if f.get("terminalReview"):
            details[-1]["terminalReview"] = True
        if measured:
            details[-1]["elapsedNS"] = f["elapsedNS"]
        if timeout:
            details[-1]["syncSourceWindow"] = f["syncSourceWindow"]
        if chaining:
            details[-1]["observedSource"] = f["observedSource"]
        if mismatch:
            details[-1]["recoveryCounts"] = f["recoveryCounts"]
    witnesses = Counter()
    observed = []
    expected = {"publishedExamples": [], "sourceReviews": [], "publishedChecks": []}
    for p in tasks:
        if blocked[p.name]:
            blocked[p.name] -= 1
            unstarted += len(p.steps)
            if sites is not None:
                sites.record(report["suite"], p, 0, set())
            continue
        skipped = continued.pop(p.name, set())
        if failures[p.name]:
            n = failures[p.name].pop(0)
            require(not skipped or n > max(skipped), "out-of-order continuation or repeated step")
            limit = max(0, n - 1)
            # An unacknowledged write receives credit only at its next confirmed boundary.
            while limit and p.steps[limit - 1].expect is None:
                pending += 1
                limit -= 1
            after += len(p.steps) - n
            rejected += int(n != 0)
        else:
            limit = len(p.steps)
            clean += int(not skipped)
        rejected += len(skipped)
        passed += limit - len(skipped)
        if sites is not None:
            sites.record(report["suite"], p, limit, skipped)
        for i, step in enumerate(p.steps[:limit], 1):
            if i not in skipped:
                witnesses.update(step.rules)
                observed.append((p.name, i, step))
            elif not getattr(step, "review", None):
                continue
            # A fully decoded failed comparison may carry a separate
            # public check. Neither outcome earns a primary witness.
            if type(step) is PublishedCall:
                expected["publishedExamples"].append(run.example_site(p, i, step))
            review = getattr(step, "review", None)
            if review:
                anchor = registry[review.rule].get("publishedAgainst")
                entry = {"history": p.name, "step": i, "rule": review.rule}
                if anchor:
                    expected["publishedChecks"].append({**entry, "against": anchor})
                else:
                    expected["sourceReviews"].append(entry)
    require(not continued and not any(failures.values()) and not +blocked,
            "too many failures or blocks for the schedule")
    require(clean == report["passedHistories"] and passed == report["passedSteps"]
            and passed + pending + rejected + after + unstarted == total, "wrong step or history totals")
    probes = {k: check_probes(report.get(k, []), v, k) for k, v in expected.items()}
    for example in report["publishedExamples"]:
        if not example["matched"]:
            witnesses[example["rule"]] -= 1
    require(dict(+witnesses) == report["passingWitnesses"], "wrong per-rule witness counts")
    if credits is not None:
        credits.server(tasks, report, observed)
    return {"programs": len(plans), "scheduled": len(tasks), "passed": clean,
            "failed": len(tasks) - clean - len(report["blocked"]), "blocked": sorted(report["blocked"]),
            "steps": {"total": total, "passed": passed, "failed": rejected, "unconfirmed": pending,
                      "uncheckedAfterFailure": after, "blocked": unstarted},
            "failures": details, "probes": probes, "offlineTests": report["offlineChecks"]["tests"],
            **({"uncheckedPositions": unexamined(plans, details, after)} if after else {}),
            **withheld_reviews(plans, details, registry),
            "optionalReplies": reply_observations.summarize(report.get("optionalReplies", []), observed),
            "transactionOutcomes": transaction_observations.summarize(report.get("transactionOutcomes", []), observed),
            "routerSelections": selection_target.summarize(report.get("routerSelections", []), observed),
            "selectionSamples": window_target.summarize(report.get("selectionSamples", []), tasks, observed),
            "stalenessSamples": lag_target.summarize(report.get("stalenessSamples", []), observed),
            "heartbeatSamples": heartbeat_target.summarize(report.get("heartbeatSamples", []), observed),
            "timeoutSamples": timeout_target.summarize(report.get("timeoutSamples", []), observed),
            "handshakeDeadlines": timeout_auth_target.summarize(report.get("handshakeDeadlines", []), tasks, observed),
            "selectionDeadlines": timeout_target.selection_summary(report.get("selectionDeadlines", []), tasks, observed),
            "gridfsDeadlines": timeout_gridfs_target.summarize(report.get("gridfsDeadlines", []), tasks, observed),
            "streamDeadlines": timeout_stream_target.summarize(report.get("streamDeadlines", []), tasks, observed),
            "vaultDeadlines": timeout_vault_target.summarize(report.get("vaultDeadlines", []), tasks, observed),
            "catalogDeadlines": catalog_deadline_target.summarize(report.get("catalogDeadlines", []), tasks, observed),
            "poolQueue": queue_target.summarize(
                report.get("poolQueue", []), tasks, observed, report.get("publishedChecks", [])),
            "poolLifetime": lifetime_target.summarize(report.get("poolLifetime", []), tasks, observed),
            "sessionDisposal": logical_end_target.summarize(report.get("sessionDisposal", []), tasks, observed),
            "monitorLimits": monitor_budget_target.summarize(report.get("monitorLimits", []), tasks, observed),
            "socketClock": socket_budget_target.summarize(report.get("socketClock", []), tasks, observed),
            "searchCalls": search_helper_target.summarize(
                report.get("searchCalls", []), tasks, observed, report.get("publishedChecks", [])),
            "poolMessages": pool_logging_target.summarize(
                report.get("poolMessages", []), tasks, observed, report.get("publishedChecks", [])),
            "cmapPrograms": cmap_target.summarize(
                report.get("cmapPrograms", []), tasks, observed, report.get("publishedChecks", [])),
            "srvValidators": srv_validator_target.summarize(report.get("srvValidators", []), tasks, observed),
            "srvRescans": srv_rescan_target.summarize(report.get("srvRescans", []), tasks, observed),
            "retryOrigins": retry_origin_target.summarize(report.get("retryOrigins", []), tasks, observed),
            "selectionWaiters": waiter_target.summarize(report.get("selectionWaiters", []), tasks, observed),
            "establishmentLimits": establishment_target.summarize(report.get("establishmentLimits", []), tasks, observed),
            "scanCooldown": cooldown_target.summarize(report.get("scanCooldown", []), tasks, observed),
            "foregroundChecks": foreground_target.summarize(
                report.get("foregroundChecks", []), tasks, observed, report.get("publishedChecks", [])),
            "overloadOptions": overload_option_target.summarize(report.get("overloadOptions", []), tasks, observed),
            "prewriteLabels": prewrite_target.summarize(
                report.get("prewriteLabels", []), tasks, observed, report.get("publishedChecks", [])),
            "serviceCertificates": service_cert_target.summarize(report.get("serviceCertificates", []), tasks, observed),
            "replySections": reply_sections_target.summarize(report.get("replySections", []), tasks, observed),
            "poolPreparation": preparation_target.summarize(report.get("poolPreparation", []), tasks, observed),
            "sessionIdentities": identity_target.summarize(report.get("sessionIdentities", []), tasks, observed),
            "ocspPaths": ocsp_target.summarize(report.get("ocspPaths", []), tasks, observed),
            "ocspStaples": staple_target.summarize(report.get("ocspStaples", []), tasks, observed),
            "scramReconnects": reconnect_target.summarize(report.get("scramReconnects", []), tasks, observed),
            "kmipStreams": kmip_target.summarize(report.get("kmipStreams", []), tasks, observed),
            "automaticBatches": automatic_target.summarize(
                report.get("automaticBatches", []), tasks, observed, report.get("publishedChecks", [])),
            "oidcFiles": oidc_files_target.summarize(
                report.get("oidcFiles", []), tasks, observed, report.get("publishedChecks", [])),
            "oidcProviders": oidc_providers_target.summarize(
                report.get("oidcProviders", []), tasks, observed, report.get("publishedChecks", [])),
            "awsConversations": aws_target.summarize(
                report.get("awsConversations", []), tasks, observed, report.get("publishedChecks", [])),
            "awsRefresh": aws_refresh_target.summarize(report.get("awsRefresh", []), tasks, observed),
            "traceFacts": trace_evidence.summarize(report.get("traceFacts", []), tasks, observed),
            "proxyClients": sfp_target.summarize(report.get("proxyClients", []), tasks, observed),
            "retryBudgets": retry_budget_target.summarize(report.get("retryBudgets", []), tasks, observed),
            "sessionBudgets": session_budget_target.summarize(report.get("sessionBudgets", []), tasks, observed),
            "inheritedBudgets": budget_target.summarize(
                report.get("inheritedBudgets", []), tasks, observed, report.get("publishedChecks", [])),
            "readDeadlines": read_deadline_target.summarize(
                report.get("readDeadlines", []), tasks, observed, report.get("publishedChecks", [])),
            "tailDeadlines": timeout_tailable_target.summarize(
                report.get("tailDeadlines", []), tasks, observed, report.get("publishedChecks", [])),
            "transactionDeadlines": timeout_transaction_target.summarize(
                report.get("transactionDeadlines", []), tasks, observed, report.get("publishedChecks", [])),
            "awaitData": await_window(report.get("awaitData", []), observed),
            "partitions": partition_window(report.get("partitions", []), observed),
            "compactionAttempts": compaction_attempts(report.get("compactionAttempts", []), observed),
            "recoveryCounts": pool_observations.summarize(report.get("recoveryCounts", []), observed),
            **{k: report[k] for k in expected if report.get(k)}}


def audit_one(key, plans, report, registry, hashes, sites=None, credits=None, *, skipped_histories=()):
    target, suite = key
    require(report["suite"] == suite and report["target"] == target, "wrong evidence source")
    require(report["historySHA256"] == {p.name: hashes[p.name] for p in plans}, "stale selection")
    reviews = contract.mandatory_reviews(plans, registry)
    require(report["mandatoryReviews"] == reviews, "inconsistent outstanding requirements")
    if target == "mongodb" or (suite == "core-v1" and target in ("memory", "durable")):
        require(not skipped_histories or target == "memory", "only memory can exclude restart histories")
        result = server_summary(plans, report, registry, sites, credits, skipped_histories=skipped_histories)
        require(report["offlineChecks"]["tests"] > 0, "missing offline checks")
        if contract.native_required(plans):
            runtime, = contract.local_cases()[contract.driver_runtime.SUITE]
            require(report.get("driverRuntime") == {"calls": len(runtime.steps), "history": runtime.name,
                    "historySHA256": hashes[runtime.name], "libmongoc": sources.C_DRIVER["version"]},
                    "missing driver version preflight")
            if contract.encryption_required(plans):
                import vault_build
                require(report.get("libmongocryptVersion") == vault_build.LIB["version"]
                        and all(k + "SHA256" in report for k in ("vaultDriver", *vault_build.LIBRARIES)),
                        "missing explicit encryption identities")
            else:
                require("driverSHA256" in report, "missing driver adapter digest")
        if any(p.profile in replica.ROUTED or p.name in (
                contract.reshard_recovery.NAME, contract.ddl_backup.NAME, contract.routed_isolation.NAME,
                contract.session_preference.INIT)
               for p in plans):
            require("routerBinarySHA256" in report, "missing router identity")
        if suite in contract.OBSERVER_SUITES:
            require("poolObserver" in report, "missing public observer identity")
        if any(type(p) is contract.driver_helpers.Program and p.steps[0].request.get("observer") == "java"
               for p in plans):
            import java_observer
            require(report.get("javaObserver") == java_observer.identity()
                    and SHA.fullmatch(report.get("javaRuntimeSHA256", "")), "wrong Java observer identity")
            if any(getattr(p, "suite", None) == contract.socks_prose.SUITE for p in plans):
                import socks_target
                require(report.get("socksFixtureSHA256") == socks_target.FIXTURE["sha256"],
                        "wrong proxy test fixture identity")
        if any(type(p) is contract.driver_helpers.Program and p.steps[0].request.get("observer") == "node"
               for p in plans):
            import node_observer
            require(report.get("nodeObserver") == node_observer.identity()
                    and SHA.fullmatch(report.get("nodeRuntimeSHA256", "")), "wrong Node observer identity")
            if any(type(p) is contract.driver_helpers.Program and p.steps[0].request.get("keyVault") for p in plans):
                import node_encryption
                require(report.get("nodeEncryption") == node_encryption.identity()
                        and SHA.fullmatch(report.get("libmongocryptSHA256", ""))
                        and SHA.fullmatch(report.get("nodeEncryptionSHA256", "")), "wrong Node encryption identity")
        examples = run.example_verdict([p for _, group in run.deployments(plans) for p in group], report)
        require(report.get("publishedExampleVerdict") == examples, "inconsistent published examples")
        open_issue = bool(reviews or report["sourceReviews"] or examples == "different")
        different = any(not item["matched"] for item in report.get("publishedChecks", []))
    else:
        require(target == "driver-model" and "driverSHA256" in report, "wrong driver target")
        if any(k.startswith("client.uri_dns_") for p in plans for s in p.steps for k in s.rules):
            require(SHA.fullmatch(report.get("dnsAdapterSHA256", "")), "missing DNS observer identity")
        result = driver_summary(plans, report)
        if credits is not None:
            credits.driver(plans, report)
        if sites is not None:
            sites.local(suite, plans, report["cases"])
        open_issue = bool(reviews)
        different = False
    verdict = ("failed" if report["failures"] else "source-review" if open_issue else
               "public-difference" if different else "passed")
    require(report["verdict"] == verdict, "inconsistent suite verdict")
    return {"target": target, "suite": suite, "verdict": verdict, "timeUTC": report["timeUTC"],
            "mandatoryReviews": sorted(reviews), **result}


def replay(path, suite, checked, offline, hashes, code):
    """Audit the exact file returned by a child against the parent's unchanged inputs."""
    require(checked == (contract.contract_id(), contract.harness_id()), "stale contract before replay")
    report = json.loads(path.read_bytes(), object_pairs_hook=unique)
    require((report.get("specSHA256"), report.get("harnessSHA256")) == checked, "stale report identity")
    require(report.get("wholeSuite") is True and report.get("offlineChecks") == offline,
            "incomplete selection or unrelated check")
    plans = run.selected(suite, None)
    result = audit_one(("mongodb", suite), plans, report, contract.rulebook(), hashes)
    verdict = result["verdict"]
    require({"passed": 0, "failed": 1, "source-review": 3, "public-difference": 3}.get(verdict) == code,
            "inconsistent replay exit code")
    require(checked == (contract.contract_id(), contract.harness_id()), "stale contract after replay")
    return verdict


def summarize(groups, reports, version, harness, registry, hashes, binaries, sites=None):
    require(set(groups) == set(reports), "incomplete reference evidence")
    results, scheduled_names, identities = [], Counter(), {}
    credits = rule_evidence.Credits()
    for key, plans in groups.items():
        digest, report = reports[key]
        require(report["specSHA256"] == version and report["harnessSHA256"] == harness, "mixed revisions")
        require(SHA.fullmatch(digest), "invalid report digest")
        result = audit_one(key, plans, report, registry, hashes, sites, credits)
        for name, value in report.items():
            if name.endswith("SHA256") and name not in ("specSHA256", "harnessSHA256", "historySHA256"):
                require(SHA.fullmatch(value) and identities.setdefault(name, value) == value, "mixed executable identity")
            if name in ("poolObserver", "helperDriver"):
                require(value == [{k: row[k] for k in ("sha256", "version")}
                                  for row in sources.ORIGINS["poolObserver"]], "wrong observer packages")
        if key[0] == "mongodb":
            require(report["binarySHA256"] == binaries["mongod"], "wrong reference executable")
            if "routerBinarySHA256" in report:
                require(report["routerBinarySHA256"] == binaries["mongos"], "wrong reference router")
        results.append({"reportSHA256": digest, **result})
        scheduled_names.update(p.name for p in plans)
    require(set(scheduled_names) == set(hashes), "incomplete history manifest")
    return {"format": "mongodb-reference-audit-v1", "server": sources.ORIGINS["release"]["version"],
            "ruleEvidence": credits.summary(registry),
            **({"commandEvidence": sites.collect()} if sites is not None else {}),
            "libmongoc": sources.C_DRIVER["version"], "specSHA256": version, "harnessSHA256": harness,
            "manifestSHA256": sources.digest(contract_export.manifest(hashes).encode("ascii")),
            "executables": identities, "uniqueHistories": len(scheduled_names),
            "suiteSelections": sum(scheduled_names.values()), "suites": results}


def publish(root=None):
    version, harness = contract.contract_id(), contract.harness_id()
    sources.verify_inventory()
    hashes = contract_export.verify(contract_export.models(), complete=True)
    groups = scheduled()
    reports = select(root or sources.CACHE / "reports", groups, hashes, version, harness)
    binaries = {k: targets.binary_id(targets.mongodb_binary(True, k)) for k in ("mongod", "mongos")}
    suites = {suite: contract.compile_plans(suite) for suite in ("all", *contract.PRIVATE_SUITES)}
    sites = command_evidence.Sites(suites, contract.LOCAL_SUITES)
    result = summarize(groups, reports, version, harness, contract.rulebook(), hashes, binaries, sites)
    result["assertionEvidence"] = assertion_evidence.publish(result, groups)
    require((version, harness) == (contract.contract_id(), contract.harness_id()), "changed during audit")
    return result
