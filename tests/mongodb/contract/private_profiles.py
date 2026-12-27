"""Compare independent public and release-specific predictions for private libmongoc calls."""

import argparse
from collections import Counter
from dataclasses import replace
import hashlib
import json
from pathlib import Path
import subprocess
import sys

import assertion_evidence
import contract  # Register the trusted local compiler before loading driver_model.
import reference_findings as refs
from reference_findings import require


def verified_programs(report, files, compiled):
    """Only trust locally compiled private programs that match the frozen manifest."""
    import contract_export

    hashes = contract_export.parse(files["histories.sha256"].decode())
    entries = {}
    selections = [s for s in report["suites"] if s["target"] == "driver-model"]
    suites = {s["suite"]: s for s in selections}
    # A newer compiler can contain entire suites added after this manifest.
    # Derive membership from the frozen names before consulting the reported verdicts.
    expected = {key for key, batch in compiled.items() if any(p.name in hashes for _, p, _ in batch)}
    require(report["libmongoc"] == "2.6.1" and len(suites) == len(selections)
            and set(suites) == expected, "different private profiles")
    failed = {}
    for suite, batch in compiled.items():
        if suite not in expected:
            continue
        row = suites[suite]
        selected = [(case, p, script) for case, p, script in batch if p.name in hashes]
        require(len(selected) == row["programs"] and sum(len(p.steps) for _, p, _ in selected) == row["calls"]["total"],
                "different program or call count in " + suite)
        for case, plan, script in selected:
            require(plan.name not in entries, "duplicated program " + plan.name)
            entries[plan.name] = (suite, case, plan, script)
        for f in row["failures"]:
            name = f["history"]
            require(name in entries and entries[name][0] == suite and name not in failed, "wrong private selection")
            plan = entries[name][2]
            require(sorted({r for s in plan.steps for r in s.rules}) == f["rules"], "wrong program rules")
            for site in (f.get("callMismatch"), f.get("peerCalls", {}).get("call"), f.get("postFailure", {}).get("mismatch")):
                if site:
                    n = site["step"]
                    require(type(n) is int and 1 <= n <= len(plan.steps), "wrong private position")
                    step = plan.steps[n - 1]
                    require(site["api"] == step.request["api"] and site["rules"] == list(step.rules),
                            "wrong private API or call rules")
            failed[name] = f
        require(row["failed"] == len(row["failures"]) and row["passed"] == len(selected) - row["failed"],
                "wrong private verdict count")
    actual = contract_export.hashes((c, p, script) for _, c, p, script in entries.values())
    require(actual == {name: hashes[name] for name in entries}, "private history digest mismatch")
    return entries, failed


def requests(plan):
    return tuple(step.request for step in plan.steps)


def peer_relation(original, release):
    from mongo80 import client_batches, client_exhaust
    from mongo80.terms import same_pattern as same

    suite, case, first, script = original
    other, second, alternate, compared = release
    require(suite == other and case is not None and second is not None, "different peer family")
    require(same(requests(first), requests(alternate)), "different C call inputs")
    require(same(case.hello(), second.hello()), "different peer handshake replies")
    # Check that no client topology or runtime flag changed alongside the predictions.
    require(same(replace(first, name=alternate.name, steps=alternate.steps), alternate), "different client settings")
    greeting = same(client_batches.greeting(case), client_batches.greeting(second))
    require(greeting or suite == "metadata", "unexpected handshake difference")
    if suite in ("insert_many", "grid-reject"):
        require(len(compared) > len(script) and same(script, compared[:len(script)]),
                "different replies before the additional requests")
        return "same calls and reply prefix"
    if suite == "exhaust":
        (one,), (two,) = script, compared
        require(one.flags == 0 and two.flags == client_exhaust.ALLOWED
                and same(replace(one, flags=two.flags), two), "different exhaust exchange")
        return "same calls and replies, alternate request flag"
    require(same(script, compared), "different private peer replies")
    changed = not same([s.expect for s in first.steps], [s.expect for s in alternate.steps])
    require(changed or not greeting, "identical predictions")
    return "same calls and replies" if greeting else "same calls and replies, alternate greeting"


def parser_relation(original, release):
    from mongo80.terms import same_pattern

    before, after = original[2], release[2]
    require(original[0] == "uri-parser" and release[0] == "uri-release", "wrong parser selection")
    require((before.source, before.index, before.first, before.last) ==
            (after.source, after.index, after.first, after.last), "different published URI position")
    require(same_pattern(before.steps[0].request, after.steps[0].request), "different URI input")
    if same_pattern(before.steps[0].expect, after.steps[0].expect):
        require(len(after.steps) > len(before.steps), "identical parsing programs")
        return "same parse prediction with extra getter"
    return "same URI constructor input"


def local_relation(original, release):
    """Require a single disputed result on the same local C invocation."""
    from mongo80.terms import same_pattern as same

    suite, case, first, script = original
    other, peer, second, replies = release
    require(suite == other and case is None and peer is None and not script and not replies
            and same(replace(first, name=second.name, steps=second.steps), second), "local program settings")
    if suite == "uri-settings":
        getter = ("mongoc_uri_get_hosts" if first.name == "uri_settings_userinfo_second_at"
                  else "mongoc_uri_get_tls")
        require(len(first.steps) == 1 and len(second.steps) == 3
                and [s.request["api"] for s in second.steps] == [
                    "mongoc_uri_new_with_error", getter, "mongoc_uri_destroy"]
                and first.steps[0].expect.fields["success"] is False
                and second.steps[0].expect.fields["success"] is True, "unexpected duplicate option control")
    else:
        require(len(first.steps) == len(second.steps), "different local call count")
    disputed = 0
    for a, b in zip(first.steps, second.steps):
        require(same(replace(a, expect=b.expect, rules=b.rules), b), "different local call input")
        disputed += not same(a.expect, b.expect)
    require(disputed == 1, "expected one different local prediction")
    if suite == "uri-settings":
        return "same URI constructor input with release getter"
    return "same local inputs and calls"


def deadline_relation(primary, release):
    from mongo80.terms import same_pattern

    a, b = primary[2], release[2]
    require(primary[0] == release[0] == "socket-calls", "wrong deadline profile")
    calls = list(requests(a))
    req = calls[-2]
    require(req["api"] == "mongoc_socket_accept" and req["deadlineUnit"] == "ms" and req["waitMS"] == 120,
            "wrong deadline call")
    calls[-2] = {**req, "deadlineUnit": "us"}
    require(same_pattern(tuple(calls), requests(b)), "deadline calls differ outside the unit")
    require(same_pattern([s.expect for s in a.steps], [s.expect for s in b.steps]), "different elapsed constraints")
    return "different deadline unit"


def uri_control(before, other, blocked):
    """A separate successful control locates the methods. It cannot unblock the original."""
    from mongo80.terms import same_pattern

    require(other[0] == "uri-controls", "different URI control selection")
    plan = other[2]
    original = before[2]
    create = plan.steps[0]
    require(create.request["api"] == "mongoc_uri_new_with_error"
            and create.request["uri"] != original.steps[0].request["uri"]
            and create.expect.fields["success"] is True and create.expect.fields["warned"] is False,
            "URI control must use a separate accepted input")
    require(original.steps[0].expect.fields["success"] is True
            and plan.profile == original.profile and len(original.steps) > 1
            and original.steps[-1].request["api"] == "mongoc_uri_destroy", "missing original handle")
    sequence = iter(plan.steps[1:])
    for step in original.steps[1:]:
        require(any(same_pattern(step.request, next_step.request) for next_step in sequence),
                "missing or unordered getter in URI control")
    require(blocked in (0, len(original.steps) - 1), "wrong blocked getter count")
    return len(original.steps) - 1


def comparisons(entries, failed):
    # Absence of a public history is insufficient evidence for an exclusion.
    from mongo80 import uri_release
    from sources import rows

    skipped = {p.name: p for p in uri_release.histories(row for row in rows("uri_cases") if row["skip"])}
    pairs, exclusions = [], []
    controls, peers = set(), set()
    for name, release in sorted(entries.items()):
        suite, case, plan, _ = release
        if suite == "uri-release":
            base = "uri_" + name.removeprefix("uri_release_")
            if base not in entries:
                require(skipped.get(name) == plan, "unexplained missing public parser")
                exclusions.append({"history": name, "passed": name not in failed})
                continue
            require(name not in skipped, "excluded parser has a public verdict")
            relation = parser_relation(entries[base], release)
        elif (suite == "uri-settings" and (name.startswith("uri_constraints_repeat_")
                                           or name == "uri_settings_userinfo_second_at_261")
              or suite in ("bson-time", "bson-prose", "bson-corpus", "dns-order", "dns-srv") and name.endswith("_261")):
            base = name.removesuffix("_261").replace("uri_constraints_repeat_", "uri_constraints_", 1)
            require(base in entries, "missing public local program")
            relation = local_relation(entries[base], release)
        elif suite == "library" and name.startswith("driver-library-rtt-") and name.endswith("_261"):
            base = name.removesuffix("_261")
            require(base in entries, "missing public RTT program")
            relation = local_relation(entries[base], release)
        elif suite == "library" and name.endswith("_261"):
            from driver_tail import description_difference
            base = name.removesuffix("_261")
            require(base in entries and entries[base][0] == suite, "missing public topology program")
            description_difference(entries[base][2], plan)
            relation = "same topology input and calls"
        elif case is not None and name.endswith("_261"):
            base = name.removesuffix("_261")
            require(base in entries, "missing public program " + base)
            relation = peer_relation(entries[base], release)
        elif name == "socket_deadline_us":
            base = "socket_deadline_ms"
            relation = deadline_relation(entries[base], release)
        else:
            continue
        require(base not in peers, "multiple release counterparts")
        peers.add(base)
        before = entries[base]
        detail = failed.get(base, {})
        post = detail.get("postFailure", {})
        blocked = detail.get("blockedByMissingURI", 0)
        if post:
            expected = "interruptedAccept" if base == "socket_deadline_ms" else name
            require(post["condition"] == expected, "different continuation condition")
        result = {"history": base, "suite": before[0], "release": name, "relation": relation,
                  "publicPass": base not in failed, "releasePass": name not in failed, "blocked": blocked,
                  "checkedCondition": post.get("condition"), "sameInputTail": detail.get("matchedAfterFailure", 0)}
        if suite == "uri-release" and plan.steps[0].expect.fields["success"] is False:
            valid = "uri_control_" + base.removeprefix("uri_")
            count = uri_control(before, entries[valid], blocked)
            controls.add(valid)
            result.update(control=valid, controlPass=valid not in failed, correspondingCalls=count)
            context = valid + "_context"
            if context in entries:
                require(entries[context][0] == "uri-controls" and len(entries[context][2].steps) == 1
                        and entries[context][2].steps[0].expect.fields["success"] is False, "wrong context control")
                controls.add(context)
                result.update(context=context, contextPass=context not in failed)
        else:
            require(not blocked, "unexpected missing handle")
        pairs.append(result)
    require(controls == {k for k, entry in entries.items() if entry[0] == "uri-controls"}, "unpaired URI controls")
    require(sum(p["blocked"] for p in pairs) == sum(f.get("blockedByMissingURI", 0) for f in failed.values()),
            "unexplained missing handles")
    return {"pairs": sorted(pairs, key=lambda p: (p["suite"], p["history"])), "skipped": exclusions,
            "otherFailures": sorted(set(failed) - peers), "programs": len(entries), "failed": len(failed)}


def inspect(report, revision, *, compiled=None):
    commit, files = refs.revision_files(revision)
    refs.collect(report, files)
    if compiled is None:
        import driver_model
        compiled = driver_model.select_suites("all")
    entries, failures = verified_programs(report, files, compiled)
    result = comparisons(entries, failures)
    lines = {line.split("  ", 1)[1]: n for n, line in enumerate(files["histories.sha256"].decode().splitlines(), 1)}
    result.update(revision=commit, contract=report["specSHA256"], positions={n: lines[n] for n in sorted(entries)})
    return result


def summary(data):
    pairs = data["pairs"]
    verdicts = Counter((p["publicPass"], p["releasePass"]) for p in pairs)
    return {"pairs": len(pairs), "both": verdicts[True, True], "releaseOnly": verdicts[False, True],
            "publicOnly": verdicts[True, False], "neither": verdicts[False, False],
            "sameCallConditions": sum(bool(p["checkedCondition"]) and p["checkedCondition"] == p["release"]
                                      for p in pairs),
            "changedUnit": sum(p["relation"] == "different deadline unit" for p in pairs),
            "supplemental": len(data["skipped"]), "supplementalPassed": sum(p["passed"] for p in data["skipped"]),
            "controls": sum("control" in p for p in pairs),
            "controlsPassed": sum(p.get("controlPass", False) for p in pairs),
            "contexts": sum("context" in p for p in pairs),
            "contextsPassed": sum(p.get("contextPass", False) for p in pairs),
            "blocked": sum(p["blocked"] for p in pairs),
            "blockedWithControl": sum(p["blocked"] for p in pairs if p.get("controlPass"))}


def markdown(data):
    totals = summary(data)
    url = refs.BLOB + data["revision"] + "/" + refs.PREFIX + "histories.sha256"

    def link(name):
        return f"[`{name}`]({url}#L{data['positions'][name]})"

    def verdict(value):
        return "pass" if value else "fail"

    text = ["# Private C driver comparisons", "",
            f"Revision `{data['revision']}` has contract digest `{data['contract'][:16]}`.",
            f"The audit SHA-256 is `{data['auditSHA256']}`.", "",
            f"Of {data['programs']} private programs, {data['programs'] - data['failed']} passed and {data['failed']} failed.",
            f"The index pairs {totals['pairs']} public programs with separate libmongoc 2.6.1 programs.",
            "It checks each compiled program against the history manifest, including any peer script.",
            "Both verdicts are independent. None of these programs certifies a database command.", "",
            "| Both passed | Only release passed | Only public passed | Neither passed |",
            "|---:|---:|---:|---:|",
            f"| {totals['both']} | {totals['releaseOnly']} | {totals['publicOnly']} | {totals['neither']} |", "",
            "The peer cases keep all C inputs. Some extend the reply script after an additional",
            "request. The exhaust and handshake cases change what the peer expects to receive.",
            "The socket control changes the time unit passed to the library. It cannot explain",
            "the result as an observation of the same call.", "",
            f"At {totals['sameCallConditions']} failed positions the original recording also met the",
            "release condition used to check later calls. An interrupted accept can allow only",
            "the cleanup to proceed. A second program passing by itself never establishes a",
            "condition on the original call.", "",
            "| Public history | Result | Release history | Result | Relation | Original continuation |",
            "|---|---|---|---|---|---|"]
    for p in data["pairs"]:
        condition = p["checkedCondition"]
        action = ("interrupted accept" if condition == "interruptedAccept"
                  else "release condition" if condition else "—")
        if p["blocked"]:
            action += f", {p['blocked']} blocked"
        if p["sameInputTail"]:
            action += f", {p['sameInputTail']} later calls passed"
        text.append(f"| {link(p['history'])} | {verdict(p['publicPass'])} | {link(p['release'])} | "
                    f"{verdict(p['releasePass'])} | {p['relation']} | {action} |")
    text.extend(["", "## Independent handle controls", "",
                 f"The original URI calls left {totals['blocked']} later calls blocked by a missing handle.",
                 f"For {totals['blockedWithControl']} a separate URI with a corrected input passed all checks.",
                 "Each control contains the same getter and destruction calls in order and may",
                 "add a getter to check the corrected field. No original call inherits its result.",
                 f"{totals['controlsPassed']} of {totals['controls']} handle controls and "
                 f"{totals['contextsPassed']} of {totals['contexts']} context controls passed.", "",
                 "| Public parser | Calls after construction | Blocked | Handle control | Result | Context | Result |",
                 "|---|---:|---:|---|---|---|---|"])
    for p in data["pairs"]:
        if "control" in p:
            extra = f"{link(p['context'])} | {verdict(p['contextPass'])}" if "context" in p else "— | —"
            text.append(f"| {link(p['history'])} | {p['correspondingCalls']} | {p['blocked']} | "
                        f"{link(p['control'])} | {verdict(p['controlPass'])} | {extra} |")
    text.extend(["", "## Excluded URI fixtures", "",
                 f"Of {totals['supplemental']} release programs for inputs excluded by the published C runner,",
                 f"{totals['supplementalPassed']} passed. They have no public program verdict.", "",
                 "| Release history | Result |", "|---|---|"])
    text.extend(f"| {link(p['history'])} | {verdict(p['passed'])} |" for p in data["skipped"])
    text.extend(["", "## Other failed programs", ""])
    text.extend([f"- {link(name)}" for name in data["otherFailures"]] or ["None."])
    return "\n".join(text) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--json", action="store_true")
    parser.add_argument("report", type=Path)
    args = parser.parse_args(argv)
    try:
        raw = args.report.read_bytes()
        report = json.loads(raw, object_pairs_hook=assertion_evidence.unique)
        data = inspect(report, args.revision)
        data["auditSHA256"] = hashlib.sha256(raw).hexdigest()
        if args.json:
            print(json.dumps({**data, "summary": summary(data)}, indent=2, sort_keys=True))
        else:
            sys.stdout.write(markdown(data))
    except (KeyError, ValueError, OSError, TypeError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
