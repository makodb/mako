"""Profile-specific obligations in a compiled contract. Never reads run reports."""

from collections import Counter, defaultdict

from mongo80 import apm, crypt_commands, legacy_hello, log_limits, prepared, shard_analysis

from mongo80.terms import CommandList, Contains, IfPresent, InterruptCommit, Number, OneOf, ProcessExit
import c_headers
import crud_declarations
import driver_scope
import driver_review
import sources


_OK = Number(1)
_ERROR = Number(0)


def outcome(pattern):
    """Classify command envelopes. A successful envelope may contain item errors."""
    if pattern is None:
        return "silent"
    if type(pattern) is ProcessExit:
        return "exit"
    if type(pattern) is InterruptCommit:
        return "interrupted"
    if isinstance(pattern, OneOf):
        variants = {outcome(choice) for choice in pattern.choices}
        return variants.pop() if len(variants) == 1 else "alternative"
    if isinstance(pattern, CommandList):
        return "ok"
    if isinstance(pattern, Contains):
        ok = pattern.fields.get("ok")
        if ok is True or ok == _OK:
            return "ok"
        if ok is False or ok == _ERROR:
            return "error"
    raise ValueError("unclassified command reply predicate")


def disposition(row):
    if row["removed"]:
        if row["wire"] or row["events"] or row["optionalEvents"]:
            raise ValueError("a removed command has a witness")
        return "removed"
    if not row["wire"]:
        return "open"
    if set(row["outcomes"]) == {"error"}:
        return "rejection only"
    if not row["outcomes"]["ok"]:
        return "no required success"
    return "partial"


def annotate_functions(functions, local):
    """Partition the public include without counting setup or availability as a call."""
    for name, row in functions.items():
        row["localCalls"] = {suite: info["calls"][name] for suite, info in local["suites"].items()
                             if name in info["calls"]}
        required = bool(row["calls"] or row["callbackCalls"])
        if name in c_headers.DECLARATION_ONLY:
            if required or row["localCalls"]:
                raise ValueError(f"a declaration-only API has a modeled call: {name}")
            row["replacement"] = c_headers.DECLARATION_ONLY[name]
            row["selection"] = "declaration-only"
        else:
            row["selection"] = "deployment" if required else "local" if row["localCalls"] else "open"


def collect(plans, fields, local):
    """Count raw requests, C API calls and required APM events independently."""
    stable = {r["symbol"] for r in sources.rows("stable") if r["role"] == "dbcommand" and r["v1"]}
    rows = {}
    for row in sources.rows("commands"):
        name = row["command"]
        items = fields[name]["fields"]
        options = [f for f in items if f["role"] == "option"]
        rows[name] = {
            "declaration": f"manual/reference/command/{name}.txt#L{row['line']}",
            "index": row["index"], "removed": row["removed"], "listedInV1": name in stable,
            "notices": row.get("notices", {}),
            "wire": Counter(), "events": Counter(), "optionalEvents": Counter(), "helperCalls": Counter(),
            "outcomes": Counter(), "recoverySteps": 0, "sourceReviews": Counter(),
            "tableCount": len(row["tables"]),
            "syntax": fields[name].get("syntax"),
            "helperParameters": [f["path"] for f in items if f["role"] == "helper"],
            "openOptions": [f["path"] for f in options if f["status"] == "open"],
            "suppliedOptions": [f["path"] for f in options if f["status"] == "witnessed"],
        }
    functions = {}
    declarations = {r["name"]: r for r in sources.rows("functions")}
    for header in sources.rows("client"):
        if header["via"] is None:
            continue
        for name, line in header["exports"].items():
            if name in functions:
                raise ValueError(f"ambiguous C declaration {name}")
            entry = declarations[name]
            if (entry["header"], entry["line"]) != (header["header"], line):
                raise ValueError(f"mismatched declaration source for {name}")
            functions[name] = {**entry, "via": header["via"], "calls": Counter(), "callbackCalls": Counter()}
    by_profile = defaultdict(Counter)
    rules = defaultdict(Counter)
    for plan in plans:
        profile = plan.profile
        counts = by_profile[profile]
        counts["histories"] += 1
        recovery = any(getattr(s, "reopen_before", False) or getattr(s, "member_event", "") == "restart-left"
                       for s in plan.steps)
        counts["recoveryHistories"] += int(recovery)
        for step in plan.steps:
            for key in step.rules:
                rules[key][profile] += 1
            if "api" in step.request:
                if step.request["api"] in crypt_commands.CONTEXTS:
                    if step.command or step.expect.fields["events"]:
                        raise ValueError("library context with command evidence")
                    counts["linkedCalls"] += 1
                    continue
                counts["clientCalls"] += 1
                functions[step.request["api"]]["calls"][profile] += 1
                for getter in apm.getters(step):
                    functions[getter]["callbackCalls"][profile] += 1
                    counts["callbackCalls"] += 1
                for event in step.expect.fields["events"]:
                    optional = isinstance(event, IfPresent)
                    name = (event.pattern if optional else event)["name"]
                    if log_limits.control(step, name):
                        counts["negativeEvents"] += 1
                        continue
                    if name in ("isMaster", "ismaster") and step.command == "hello":
                        name = step.command
                    group = "optionalEvents" if optional else "events"
                    rows[name][group][profile] += 1
                    counts[group] += 1
                continue
            if type(step) is shard_analysis.Analyze:
                counts["shellCalls"] += 1
                rows[step.command]["helperCalls"][profile] += 1
                continue
            if type(step) is legacy_hello.Greeting:
                counts["legacyHandshakes"] += 1
                continue
            if step.command == prepared.SETUP:
                counts["transactionPreparations"] += 1
                continue
            counts["wireSteps"] += 1
            row = rows[step.command]
            row["wire"][profile] += 1
            row["recoverySteps"] += int(recovery)
            row["outcomes"][outcome(step.expect)] += 1
            if step.review:
                row["sourceReviews"][step.review.rule] += 1
    for name, row in rows.items():
        if sum(row["wire"].values()) != fields[name]["rawOperations"]:
            raise ValueError(f"inconsistent raw operation count for {name}")
        row["status"] = disposition(row)
    annotate_functions(functions, local)
    return {"profiles": dict(by_profile), "commands": rows, "publicFunctions": functions,
            "ruleWitnesses": dict(sorted(rules.items()))}

def table(header, rows):
    yield "| " + " | ".join(header) + " |"
    yield "|" + "---|" * len(header)
    for row in rows:
        if len(row) != len(header):
            raise ValueError("inconsistent table width")
        yield "| " + " | ".join(str(x) for x in row) + " |"
    yield ""


def notice_links(notices):
    origin = sources.ORIGINS["manual"]
    base = f"https://github.com/{origin['repository']}/blob/{origin['revision']}/{origin['root']}/"
    return [f"[{label}]({base}{refs[-1].removeprefix('manual/')})" for label, refs in notices.items()]


def markdown(report):
    """Generate a standalone, deterministic snapshot for the versioned guide."""
    data = report["matrix"]
    profiles = sorted(data["profiles"])
    rows = data["commands"]
    stats = Counter(row["status"] for row in rows.values())
    yield "# MongoDB 8.0 contract coverage"
    yield ""
    yield f"Snapshot `{report['specSHA256'][:16]}`. Regenerate with `coverage --matrix`."
    yield "These counts describe generated checks. A verdict for an individual target requires a separate run."
    yield ""
    yield (f"Of {len(rows)} command pages, {stats['partial']} have a required successful reply, "
           f"{stats['open']} {'lacks' if stats['open'] == 1 else 'lack'} a raw example "
           f"and {stats['removed']} were removed.")
    if stats['rejection only'] or stats['no required success']:
        yield (f"Rejection cases alone cover {stats['rejection only']} pages. "
               f"Other checks without a required success cover {stats['no required success']}.")
    active = [r for r in rows.values() if not r["removed"]]
    errors = sum(bool(r["outcomes"].get("error")) for r in active)
    both = sum(bool(r["outcomes"].get("error") and r["outcomes"].get("ok")) for r in active)
    yield (f"Of {len(active)} active commands, {errors} have a required command error and {both} have both "
           "a required success and a required error. Item errors, command alternatives with a success "
           "branch and client-side rejections do not establish a command error.")
    yield "No command is certified complete."
    gated = report["prerequisites"]
    yield ""
    yield (f"Separate [prerequisite contracts](prerequisites.md) contain {gated['rules']} rules in "
           f"{len(gated['programs'])} programs, with {gated['commands']} command operations and "
           f"{gated['observations']} other observations. They are excluded from all scheduled counts "
           "and have no live verdicts. Use `export --prerequisites` for the canonical predicates.")
    yield ""
    release = report["declarations"]
    forms, types = release["commands"], release["types"]
    paths, generic = release["inputs"], release["generic"]
    yield "## Release declarations"
    yield ""
    yield (f"MongoDB {release['version']} supplies {forms['commands']} direct command declarations, "
           f"{forms['request']} named requests and {forms['options']} argument options structure. "
           f"{forms['manual']} active pages have no direct IDL binding. The "
           "[inventory](inventory/declarations.jsonl) also identifies "
           f"{forms['aliases']} command aliases, {forms['replies']} reply bindings, "
           f"{types['structs']} structures, {types['enums']} enumerations and {types['types']} types.")
    literals = release["aliases"]
    yield (f"Across those aliases and the deprecated shardcollection request name, "
           f"{sum(bool(a['success']) for a in literals.values())} of {len(literals)} spellings occur as "
           "the literal first BSON key in requests requiring success. Each request counts once under "
           "the corresponding canonical command.")
    yield ""
    yield (f"Of the command-specific input paths, {paths['success']} occur in a raw request requiring "
           f"a successful command envelope, {paths['other']} occur only in other requests and "
           f"{paths['absent']} have no example. {paths['internal']} paths are internal or ignored. "
           f"{paths['outsideManualInputs']} paths have no exact name match in the manual option and syntax "
           "ledgers. Neither path presence nor a successful envelope proves that the option took effect.")
    yield (f"{paths.get('internalHandshakeOnly', 0)} successful command-specific paths require an "
           "internal-client greeting in every positive witness. The detailed inventory marks these "
           "separately from fields explicitly declared internal or ignored. "
           f"{paths.get('testCommandsOnly', 0)} paths require the private preset-router fixture for every "
           "positive example.")
    limits = release["inputDispositions"]
    bson = release["bsonInputs"]
    yield ""
    yield (f"The release type audit covers {bson['paths']} command and generic paths. "
           f"It checks {bson['checked']:,} values against declared BSON forms, enum literals, bounds and "
           f"sourced value constraints. It leaves {bson.get('custom', 0):,} values for unmodeled forms and "
           f"{bson['ignored']:,} are explicitly ignored at this layer. "
           "These are value counts, including nested members and repeated uses.")
    yield (f"Of {bson['outside']} values outside the declaration, {bson['rejected']} occur in requests requiring "
           f"a command error across {bson['pathsWithRejection']} paths. "
           f"A second declaration and an independent rejection check cover {bson['alternate']} other occurrences. "
           "An expected command error need not have been caused by a particular field. "
           f"See the domain entry for each path in `coverage --details`. Its `customParsers` table gives "
           f"the checked forms and sources for {len(release['customParsers'])} additional BSON serializers. "
           f"The `customValidators` table gives {len(release['customValidators'])} named constraints.")
    yield (f"Of the paths without a primary type rejection, {bson.get('boundary.allTypes', 0)} "
           "accept any BSON type and have a positive prediction for each of the 21 type tags, "
           f"{bson.get('boundary.ignored', 0)} are ignored by the declaration and "
           f"{bson.get('boundary.competing', 0)} have a competing declaration. "
           f"{bson.get('boundary.open', 0)} remain open in this accounting. "
           "The type audit does not establish the full domain of custom validators.")
    yield ""
    yield (f"The {paths['other']} paths without a successful command envelope have reviewed outcomes. "
           f"Shutdown checks process exit for {limits['clean-exit']} options. The other "
           f"{paths['other'] - limits['clean-exit']} require a command error. "
           "These include the removed applyOps precondition, its three transaction fields, the retired "
           "encryption cache name, direct use of the temporary collection flag and six internal child "
           "session selectors. Each detailed entry identifies a rule and witness. The temporary flag "
           "also has a separate positive replay test.")
    yield ""
    yield (f"Across generic request paths, {generic.get('success', 0)} have a required success, "
           f"{generic.get('other', 0)} have other inputs only and {generic.get('absent', 0)} are absent. "
           "Use `coverage --command NAME` for release fields, provenance, type expressions, "
           "counts and a named witness. Generic fields have a separate list in the detailed report.")
    yield ""
    for label, counts in (("command-specific", release["replies"]), ("generic", release["genericReplyCounts"])):
        yield (f"Of {sum(counts.values())} {label} reply paths, {counts.get('required', 0)} are required "
               f"on at least one successful response, {counts.get('conditional', 0)} have only conditional "
               f"positive checks, {counts.get('forbidden', 0)} are checked for omission only on success, "
               f"{counts.get('excluded', 0)} are under an explicitly forbidden parent, "
               f"{counts.get('other', 0)} occur only on other outcomes and {counts.get('unmentioned', 0)} "
               "lack explicit checks.")
        yield ""
    manual = release["manualResults"]
    yield (f"The {manual['rows']} manual result rows refer to {sum(manual.values()) - manual['rows']} "
           f"reply paths. Of these, {manual.get('required', 0)} are required on success, "
           f"{manual.get('conditional', 0)} have conditional positive checks, "
           f"{manual.get('forbidden', 0)} have omission checks only on success, "
           f"{manual.get('pending', 0)} have checks only on intermediate polls, "
           f"{manual.get('other', 0)} have other outcomes only and {manual.get('unmentioned', 0)} lack checks. "
           "See `fields[].replyBindings` for the wire command, full path and example steps. Both lock "
           "queues and both replica set clocks have separate entries. Cleanup progress in the removeShard "
           "table belongs to transitionToDedicatedConfigServer.")
    yield ""
    yield ("These counts track named predicates in primary OP_MSG replies. An optional field, a "
           "possible alternative or an element of a possibly empty array gives no required-field "
           "credit. Children of an excluded field have no observations of their own. "
           "Empty reply declarations impose no field obligations through this inventory.")
    scope = release["replyScope"]
    reviewed = scope["paths"]
    yield ""
    yield (f"The [reply conditions](mongo80/reply_scope.py) link {reviewed['conditional']} conditional "
           f"paths and {reviewed['forbidden']} omission checks to {scope['rules']} named rules. "
           f"Of the remaining paths, {reviewed.get('mixed', 0)} combine a required check in one context "
           "with a conditional or omission check elsewhere. "
           f"Another {reviewed['excluded']} paths point to the excluded parent. "
           f"Across the release and manual tables, {sum(scope['conditionalChecks'].values()):,} conditional "
           "field checks are scheduled. Inspect `scope` for the witness and its limits. "
           "The reference audit counts actual field presence separately.")
    if release["apiDisagreement"]:
        yield ("The command list and IDL differ on Stable API membership for " +
               ", ".join(f"`{n}`" for n in release["apiDisagreement"]) + ".")
    api = release["strictAPI"]
    yield ""
    yield (f"Strict v1 requests require success for {api.get('listedChecked', 0)}/{api['listed']} commands "
           f"listed in the manual and {api.get('additionalChecked', 0)}/{api['additional']} additional release "
           f"commands. For {api.get('outsideChecked', 0)}/{api['outside']} commands outside that set, "
           "a strict request requires APIStrictError (323). Each check uses the canonical command name. "
           "An unstable option on a listed command gives no command exclusion credit. "
           "See `strictAPI` in the command details for counts and example steps.")
    yield ""
    labels = Counter(label.split()[0] for row in rows.values() for label in row["notices"])
    yield (f"The pinned manual marks {labels['Atlas']} commands as Atlas only, "
           f"{labels['internal']} as internal and {labels['deprecated']} as deprecated. "
           "These notices can overlap removal and coverage status. Each notice links to its source.")
    yield ""
    deployment = report["inventory"]["deployments"]
    yield "## Command availability"
    yield ""
    yield ("The inventory classifies each page once, giving removal and specific prerequisites priority "
           "over general environment lists. Use `coverage --command NAME` for the cited fragments and "
           "the required raw outcomes in each tested profile. A listed edition does not establish "
           "permission, topology, feature configuration or success.")
    yield ""
    yield from table(["Scope used for the reference checks", "Pages"], deployment["scopes"].items())
    yield ("The following notices describe Atlas availability in the pinned pages, including retained "
           "historical pages. They give no credit for an Atlas execution. The three search commands "
           "use a private service peer. The auditing commands have rejection cases in Community and "
           "separate positive prerequisite programs.")
    yield ""
    yield from table(["Atlas notice", "Pages"], deployment["atlasNotices"].items())
    yield ("The manual cites a missing `.txt` fragment for "
           + ", ".join(f"`{name}`" for name in deployment["reviewedSuffixes"])
           + ". Retain each original include alongside the reviewed `.rst` source.")
    yield ""
    yield "## Deployment profiles"
    yield ""
    yield ("Standalone uses defaults. Configured uses explicit startup settings. "
           "Sampled-queries collects statistics on a private standalone with full sampling. "
           "Search-peer validates MongoDB with a loopback service returning scripted index receipts and hits. "
           "It provides no evidence for real index construction or ranking. "
           "Log-rename and log-reopen observe distinct private file destinations. "
           "TLS-files checks private loopback certificate replacement with no users or data. "
           "Certificate-users checks a local X.509 identity and read-only grants. "
           "Private-shutdown owns one process and its storage directory. "
           "Historical-series disables the TTL worker only for the published historical driver inputs. "
           "No-scripting disables server-side JavaScript. Replica uses one voting "
           "member. Voters uses three private data-bearing processes and needs persistent storage. "
           "The optional member-discovery history adds an arbiter to its own group. "
           "Await-commit uses five data members with one electable primary. "
           "Initial-sync uses two established members and one new nonvoting member. "
           "Preset-router enables test commands only on the private config shard and its router. "
           "Session-store shortens the logical session refresh period. Sampling uses a private "
           "replica with shorter sample refresh, write and retention intervals. Router adds a query "
           "router and one config shard. Two-shards uses a separate replica set and process "
           "for a second shard. Two-routers provides two routing addresses on a single config shard. "
           "Two-shard-routers combines two routing addresses and two voting shards. Shard-candidate restarts a "
           "private replica set in shard mode before admission. Secure requires TLS and access "
           "control. Recovery histories require persistent "
           "storage and are included in the totals. Shell calls exercise a published collection "
           "method. They receive no raw command, option or C event credit. "
           "The 8.0 OP_QUERY handshake exception is counted separately from OP_MSG operations. "
           "The private prepareTransaction fixture receives no public command credit. "
           "OP_MSG steps and C events count logical refreshes even when a server pushes a batch. "
           "See responseStreams in a target report for actual stream request and reply counts.")
    yield ""
    yield from table(["Profile", "Histories", "With recovery", "Public OP_MSG steps", "Prepare steps",
                      "OP_QUERY handshakes", "Shell calls", "C calls", "libmongocrypt contexts",
                      "Callback getters", "Required C events", "Optional C events", "Unknown command controls"],
                     ([key, c["histories"], c["recoveryHistories"], c["wireSteps"], c["transactionPreparations"],
                       c["legacyHandshakes"], c["shellCalls"], c["clientCalls"], c["linkedCalls"], c["callbackCalls"],
                       c["events"], c["optionalEvents"], c["negativeEvents"]]
                      for key, c in sorted(data["profiles"].items())))
    yield "### Source questions"
    yield ""
    audit = report["reviewLedger"]
    yield (f"Of {audit['opened']} original questions, {len(audit['decisions'])} have "
           f"[recorded decisions](reviews.json) and {len(audit['remaining'])} remain open. "
           f"{len(audit['additional'])} new questions are open. A decision identifies the applicable "
           "rule. Its live result is recorded separately.")
    if audit.get("retained"):
        count = sum(d["checks"] for d in audit["retained"].values())
        yield (f"The ledger retains {len(audit['retained'])} primary rules after {count} missed checks "
               "at their cited audits. These decisions explain which requirement to keep. "
               "They provide no passing credit and do not replace independent comparisons.")
    yield ""
    decisions = {**audit["decisions"], **audit["supplemental"]}
    for key, record in sorted(report["publishedChecks"].items()):
        question = key if key in decisions else record["against"]
        unit = "check" if record["witnesses"] == 1 else "checks"
        yield (f"- `{key}` has {record['witnesses']} independent public {unit} alongside "
               f"`{record['against']}`. {decisions[question]['reason']}")
    for key, review in sorted(report["sourceReviews"].items()):
        unit = "check" if review["witnesses"] == 1 else "checks"
        yield f"- `{key}` has {review['witnesses']} {unit} under review. {review['reason']}"
    for key, reason in report["mandatoryReviews"].items():
        yield f"- `{key}` remains mandatory during review. {reason}"
    if not report["sourceReviews"] and not report["mandatoryReviews"]:
        yield "No separate review predicates are registered."
    yield ""
    yield "### Wire rules"
    yield ""
    yield from table(["Rule", *profiles], ([f"`{name}`", *(c[p] for p in profiles)]
                     for name, c in data["ruleWitnesses"].items() if name.startswith("wire.")))
    yield "## Command obligations"
    yield ""
    yield ("The profile columns count raw requests. **OK** and **Error** count required command outcomes. "
           "A successful command can include individual write errors. Silent writes, interrupted commits, clean exits and variable outcomes "
           "appear only in the profile counts. **C events** counts required command-started events separately.")
    yield ""
    yield ("**Options** counts supplied paths over candidate request options in recognized tables. "
           "A dash means no such rows were extracted. See `coverage --command NAME` for source positions "
           "and open paths. The categories come from the manual index.")
    yield ""
    counts = report["fieldLedger"]
    first = report["declarations"]["firstArguments"]
    wc = report["declarations"]["writeConcern"]
    yield (f"The release write concern table marks {wc['unsupported']} commands as unsupported. "
           f"{wc['unsupportedChecked']} have a raw rejection requiring InvalidOptions without writeConcernError. "
           f"Of {wc['test']} ordinary entries with a test definition, {wc['acknowledged']} require a successful "
           "raw response without writeConcernError for an explicit concern. "
           f"{sum(wc[k] for k in ('directShardOnly', 'internal', 'unrelated', 'deprecated'))} commands "
           "have other skip reasons. These counts concern individual requests. Output modes and deployment "
           "requirements still apply. The separate time-series table refers to another command in "
           f"{wc['viewOther']} case.")
    yield ""
    modes = report["declarations"]["namedConcerns"]
    yield (f"The named write concern tables define {modes['replica']} replica cases and "
           f"{modes['router']} router cases. {modes['paired']} have both a majority and an undefined mode "
           "with subsequent observations. See `writeConcern.modes` for source lines and paired steps. "
           "These are modeled operations with private data, ranges and output keys. "
           "The original JavaScript programs are not executed.")
    yield ""
    application = report["declarations"]["concernDefaults"]
    yield (f"The default read and write concern test selects {application['test']} commands, "
           f"{application['read']} with a read check and {application['write']} with a write check. "
           f"It uses the profiler for {application['profile']} commands and the global log for "
           f"{application['log']}. Across seven scenarios, {application['measured']}/{application['cases']} "
           f"command, deployment and scenario combinations have an operation paired with its observation. "
           f"All applicable combinations are modeled for {application['completeSets']} commands. "
           "See `concernDefaults` in each command record. A skip in this defaults table makes no claim "
           "about accepting an explicit concern.")
    yield ""
    total = sum(first[key] for key in ("table", "inputs", "alternate", "supplement"))
    yield (f"First argument checks cover {first['witnessed']} of {total} current commands. "
           f"The sources are {first['table']} table rows, {first['inputs']} templates, "
           f"{first['alternate']} alternate sources and {first['supplement']} additional arguments "
           "from pages whose tables describe other fields. "
           f"There are {first['supplied']:,} requests with the documented form across all wire spellings "
           f"and {first.get('malformed', 0)} deliberately malformed arguments. "
           f"Direct success is required for {first['positive']} commands.")
    yield ""
    yield (f"Requests supply {counts['witnessedArgument']} of {counts['argument']} argument rows and "
           f"{counts['witnessedOption']} of {counts['option']} option rows. "
           f"{counts['typeChecked']} rows have type checks. "
           f"{counts['withoutFieldTable']} pages have no recognized field table. "
           "A supplied option may have only rejection cases.")
    yield ""
    options = report["optionEvidence"]
    checks = options["totals"]
    overlap = checks["typePair"]["planned"] + checks["valuePair"]["planned"] - checks["paired"]["planned"]
    yield (f"Of {options['distinct']} distinct command and option paths, "
           f"{checks['accepted']['planned']} require a successful command envelope and "
           f"{checks['invalidType']['planned']} have an explicit type rejection. "
           f"Same-history [option pairs](README.md#option-pairs) cover {checks['paired']['planned']} paths. "
           f"Of those, {checks['typePair']['planned']} change the type and "
           f"{checks['valuePair']['planned']} change a value within the documented form. "
           f"Both comparisons occur for {overlap} paths. "
           "A pair is a request contrast. The cause of a failure needs independent evidence.")
    if "unrestricted" in options:
        kinds = options["unrestricted"]
        yield ""
        yield (f"{kinds['planned']} of {kinds['paths']} unrestricted fields supply at least two BSON types "
               "on expected success or clean exit. These are separate from type rejections.")
    if "cleanExit" in checks:
        yield ""
        yield (f"{checks['cleanExit']['planned']} shutdown options use a clean exit as the positive outcome. "
               f"{checks['exitPair']['planned']} have a paired type rejection. "
               "No process exit counts as a successful command envelope.")
    if "forwardedPair" in checks:
        yield ""
        yield (f"Separately, {checks['forwardedPair']['planned']} nested Search paths require exact forwarding "
               "to the private scripted peer and propagation of its supplied error. "
               "These receive no local type rejection or hosted-service validation credit.")
    yield ""
    for name, row in rows.items():
        if row["helperParameters"]:
            parameters = ", ".join(f"`{key}`" for key in row["helperParameters"])
            yield (f"The `{name}` shell helper describes {parameters}. "
                   f"The model schedules {sum(row['helperCalls'].values())} shell calls. "
                   "These parameters remain separate from raw command option coverage.")
            yield ""
    yield "### Inputs outside field tables"
    yield ""
    yield (f"Of the pages without a field table, {counts['syntaxReviewed']} have a reviewed "
           f"manual request template and {counts['syntaxMissing']} lack one. The remaining "
           f"{counts['withoutFieldTable'] - counts['syntaxReviewed'] - counts['syntaxMissing']} were removed. "
           f"Separate syntax checks cover {counts['syntaxWitnessed']} of {counts['syntaxInput']} selected "
           f"paths. Missing inputs account for {counts.get('syntaxOpen', 0)} paths. "
           f"Unresolved source readings account for {counts.get('syntaxUnresolved', 0)}. "
           f"Among these paths, {counts.get('syntaxPathsWithRejection', 0)} also have a designated "
           "type rejection. These rejections receive no positive occurrence credit. "
           "The counts include each command argument. Nested fields count "
           "separately. A matching input establishes its form only.")
    yield ""
    yield ("Release declarations, tests and the authentication specification supply "
           f"{counts.get('alternateWitnessed', 0)} of {counts['alternatePaths']} additional positive input forms for the "
           f"{counts['alternatePages']} active pages without manual templates. "
           f"{counts.get('alternatePathsWithRejection', 0)} forms have separate type rejections. "
           "These forms are counted separately. See `coverage --command NAME` for source locations.")
    yield ""
    for name, row in rows.items():
        if syntax := row["syntax"]:
            if not syntax["inputs"]:
                forms = ", ".join(f"`{s['path']}` ({s['form']})" for s in syntax["alternate"])
                yield f"- `{name}` has an alternate source for {forms}."
            for status, message in (("open", "lacks an input for"), ("unresolved", "needs a source review for")):
                missing = [f"`{s['path']}`" for s in syntax["inputs"] if s["status"] == status]
                if missing:
                    yield f"- `{name}` {message} {', '.join(missing)}."
    yield ""
    sections = defaultdict(dict)
    for name, row in rows.items():
        sections[row["index"] or "Outside the command index"][name] = row
    for title, commands in sorted(sections.items()):
        yield f"### {title}"
        yield ""
        entries = []
        for name, item in sorted(commands.items()):
            shown = len(item["suppliedOptions"])
            count = shown + len(item["openOptions"])
            status = "removed in " + item["removed"] if item["removed"] else item["status"]
            status = ", ".join([status, *notice_links(item["notices"])])
            entries.append([f"`{name}`", status, *(item["wire"][p] for p in profiles),
                            item["outcomes"]["ok"], item["outcomes"]["error"],
                            sum(item["events"].values()), f"{shown}/{count}" if count else "—"])
        yield from table(["Command", "Status", *profiles, "OK", "Error", "C events", "Options"], entries)
    yield "## Sharding metadata diagnostics"
    yield ""
    yield ("Every type has an offline catalog fixture. The separate `metadata-indexes` suite "
           "uses public index commands to exercise InconsistentIndex on two private shards. "
           "No other damaged catalog has deployment credit.")
    yield ""
    yield from table(["Result type", "Condition", "Documented detail fields"], [
        [f"`{r['type']}`", r["status"], ", ".join(f"`{f}`" for f in r["fields"])]
        for r in report["inconsistencies"]])
    yield "## Operator pages"
    yield ""
    yield "A citation can support a related rule. It does not establish complete operator semantics."
    yield ""
    info = report["inventory"]
    yield (f"The manual has {info['operatorDeclarations']} role-specific declarations. "
           f"The MQL indexes and shared tables contain {info['operatorReferences']} distinct typed references. "
           "Matching requires both role and symbol. The lists below retain unmatched records in both directions.")
    yield ""
    for label, field in (("References without a declaration", "referencesWithoutDeclaration"),
                         ("Declarations without a typed index reference", "declarationsWithoutReference"),
                         ("Pages without a declaration", "operatorPagesWithoutDeclaration")):
        entries = ", ".join(f"`{x}`" for x in info[field])
        yield f"- {label} include {entries}." if entries else f"- {label} have no entries."
    yield ""
    pages = defaultdict(Counter)
    for name, ids in report["operatorSources"].items():
        pages[name.split("/")[0]]["cited" if ids else "open"] += 1
    yield from table(["Family", "Cited", "Without a citation"],
                     ([name, counts["cited"], counts["open"]] for name, counts in sorted(pages.items())))
    yield "### Operator inputs by role"
    yield ""
    yield ("Join declarations and index entries by role and symbol. Count an input once per role and "
           "symbol per raw request or required C command event. **OK** counts forms with at least one "
           "required successful command envelope, excluding explicit item errors. "
           "**C event** includes required started events on failure paths. "
           "**Declared** requires an occurrence and a rule citing its declaration page on the same step. "
           "**Stage text** counts only roles without a pipeline declaration where a rule on that step "
           "cites both the typed reference and the description of the stage on its page. "
           "No count implies a successful run or complete semantics.")
    yield ""
    roles = defaultdict(Counter)
    missing = []
    for label, row in report["operatorUsage"].items():
        role, _ = label.split()
        counts = roles[role]
        counts["total"] += 1
        events = row["occurrences"]
        counts["ok"] += bool(events.get("ok"))
        counts["c"] += bool(events.get("requiredC"))
        counts["linked"] += bool(row["citedOnStep"])
        counts["text"] += bool(row.get("stageCitations"))
        if not events.get("ok"):
            missing.append(label)
    yield from table(["Role", "Forms", "OK", "C event", "Declared", "Stage text"],
                     ([name, c["total"], c["ok"], c["c"], c["linked"], c["text"]]
                      for name, c in sorted(roles.items())))
    if missing:
        yield "Forms without a required successful raw example include " + ", ".join(f"`{x}`" for x in missing) + "."
        yield ""
    yield ("Use `coverage --operator '$max'` to inspect the four separate roles of one name. "
           "The syntax walk skips stored payloads, quoted literals, explain wrappers, replies and "
           "unrecognized contexts. See the guide for the exact limits.")
    yield ""
    yield "### Operator notices and uncited pages"
    yield ""
    yield ("Include every page with a scope or deprecation notice and every page lacking rule evidence. "
           "A source notice never contributes a witness. The aggregation interface page indexes four "
           "commands. The queryStats logging page gives redaction and record examples. The release "
           "test supplies the server log levels. The Atlas settings procedure has no command of its own.")
    yield ""
    notices = info["operatorNotices"]
    yield from table(["Page", "Notice", "Citing rules"],
                     ([f"`{name}`", ", ".join(notice_links(notices.get(name, {}))) or "—", len(ids)]
                      for name, ids in sorted(report["operatorSources"].items()) if name in notices or not ids))
    yield "## Server test commands"
    yield ""
    yield (f"The [failpoint suite](README.md#test-commands) defines {len(report['testCommands'])} "
           "separate histories. The public command table excludes this opt-in test interface.")
    yield ""
    yield from driver_scope.markdown(report["driverSources"])
    yield from driver_review.summary(report["driverReview"])
    yield from crud_declarations.markdown(report["crudSurface"])
    yield "## Published C driver tests"
    yield ""
    yield (f"The [server fault suite](README.md#server-faults) exercises {len(report['serverFaults'])} "
           "published libmongoc cases with a private standalone or replica set. Each installation has a separate "
           "assertion link. The default suite excludes these controls.")
    yield ""
    yield (f"The [router fault suite](README.md#router-faults) targets {len(report['routerFaults'])} "
           "transactions on two private routers. Two equivalent runner examples share declared histories.")
    yield ""
    yield (f"The [discovery fault suite](README.md#discovery-faults) runs {len(report['discoveryFaults'])} "
           "pool programs with a separate control client. Each checks installation, entry counts and cleanup.")
    yield ""
    yield (f"The [pool fault suite](README.md#pool-faults) observes {len(report['poolFaults'])} "
           "pool programs under installed server faults. Its public callbacks come from the Python observer.")
    yield ""
    yield (f"The [driver helper suite](README.md#driver-helpers) adds {len(report['driverHelpers'])} "
           "public API programs. The C driver retains its own verdict and capability limits.")
    yield ""
    yield (f"The [authenticated retry suite](README.md#authenticated-retries) has "
           f"{len(report['authenticatedRetries']) - 1} pool observer programs plus replica setup. "
           "The literal network failures and the extra code 91 controls keep separate verdicts.")
    yield ""
    yield (f"The [authentication monitoring suite](README.md#authentication-monitoring) runs "
           f"{len(report['authMonitoring'])} authenticated standalone programs. "
           "These check public pool and server discovery events separately from the replica retry cases.")
    yield ""
    yield (f"The [balanced pool suite](README.md#load-balanced-services) checks "
           f"{len(report['balancedPools']) - 1} programs on one or two private services. "
           "The observer reports pool events even when the C runner omits them.")
    yield ""
    yield (f"The separate [pool event suite](README.md#pool-events) covers {len(report['poolEvents'])} "
           "published cases with a second driver. Run it explicitly. The default deployment "
           "and libmongoc totals exclude those programs.")
    yield ""
    corpus = info["unifiedCases"]
    counts = corpus["total"]
    yield (f"The {info['unifiedSuites']} unified files contain {counts['total']} cases and "
           f"{counts['operations']} operation nodes, including callbacks and thread bodies. "
           "Candidate means the published requirements admit an ordinary single, replica or sharded 8.0 "
           "deployment. Conditional cases require a different topology or additional settings. "
           "A source audit checks selected assertions against the model offline. "
           "Named history counts audited cases linked to a deployment or a synthetic peer. "
           "A link records an executable obligation, independent of its verdict. "
           "See [the case index](README.md#published-driver-cases) for scope and source links.")
    yield ""
    rows = [*corpus["groups"].items(), ("Total", counts)]
    yield from table(["Suite group", "Cases", "Candidate", "Conditional", "Other version",
                      "No common topology", "Author skip", "Runner exclusion", "Source audit", "Named history"],
                     ([name, *(c.get(k, 0) for k in ("total", "candidate", "conditional", "other-version",
                                                     "no-common-topology", "skip", "runnerSkip", "checked", "linked"))]
                      for name, c in rows))
    skipped = info["runnerSkips"]
    yield (f"The [C runner exclusions](README.md#c-runner-exclusions) are an independent column. "
           f"Of {skipped['selectors']} static selectors, {skipped['duplicates']} repeat an earlier entry "
           f"and {skipped['unmatched']} have no match in this corpus. "
           f"The rest cover {skipped['cases']} cases, including {skipped['candidate']} ordinary candidates "
           f"and {skipped['linked']} cases with a named contract history. "
           "A runner exclusion leaves the contract obligation in place.")
    yield ""
    yield "### Published assertions"
    yield ""
    audit = info["assertions"]
    states = ("modeled", "partial", "open", "gated", "ignored")
    yield (f"The [assertion index](README.md#published-assertions) records {sum(audit['total'].values()):,} "
           "source locations. Each operation contributes a result, error, expected success or explicit ignore. "
           "Group rows check sequence requirements, including groups that require silence. "
           "Individual events and log messages have separate rows. Modeled means the source assertion has "
           "a reviewed mapping to the executable contract. Partial covers a narrower observation. "
           "Open includes linked cases awaiting assertion review. Gated includes unmet prerequisites and "
           "version exclusions. Execution verdicts are separate.")
    yield ""
    def audit_rows(mapping):
        for key, values in [*mapping.items(), ("Total", audit["total"])]:
            yield [key, sum(values.values()), *(values.get(k, 0) for k in states)]
    for header, key in (("Kind", "byKind"), ("Suite group", "byFamily")):
        yield from table([header, "Sites", "Modeled", "Partial", "Open", "Gated", "Ignored"],
                         audit_rows(audit[key]))
    conditional = info["conditional"]
    yield (f"The [conditional contracts](inventory/conditional.jsonl) cover the remaining "
           f"{conditional['cases']} conditional cases and {conditional['sites']:,} gated assertion sites. "
           f"{sum(conditional['explicit'].values())} cases link to {conditional['explicitHistories']} distinct "
           "local histories for separate checks. "
           f"{conditional['controlHistories']} server controls cover {conditional['controlOperations']} operations "
           f"in {conditional['controlCases']} other cases. The original prerequisites stay in effect. "
           "A successful control leaves the published case gated.")
    yield ""
    yield "## C driver entry points"
    yield ""
    model = report["driverModel"]
    local = report["driverLocal"]
    added = {api for group in local["suites"].values() for api in group["calls"]
             if api not in local["libbson"] and not data["publicFunctions"][api]["calls"]
             and not data["publicFunctions"][api]["callbackCalls"]}
    yield (f"Local C programs select {len(added)} additional libmongoc entry points and "
           f"{len(local['libbson'])} libbson functions for [time](inventory/bson_time.jsonl), "
           "[vectors](inventory/bson_vector_api.jsonl), [BSON prose](inventory/bson_prose_api.jsonl) "
           "and the [corpus](inventory/bson_corpus_api.jsonl) "
           "outside the deployment totals. "
           f"The URI runner excludes {len(local['uriSkips'])} [published cases](inventory/uri_cases.jsonl). "
           "The local results carry no deployment credit.")
    yield ""
    yield from table(["Local suite", "Programs", "API calls", "Distinct functions"],
                     ([name, group["cases"], sum(group["calls"].values()), len(group["calls"])]
                      for name, group in sorted(local["suites"].items())))
    for rule, reason in local["mandatoryReviews"].items():
        yield f"- `{rule}` remains mandatory during local source review. {reason}"
    yield ""
    yield (f"The separate `driver-model` check has {len(model['cases'])} cases covering "
           f"{len(model['rules'])} rules against a synthetic peer. "
           "They are excluded from deployment, command and call totals.")
    yield ""
    yield from table(["Driver suite", "C entry point", "Cases"],
                     ([name, f"`{suite['api']}`", len(suite["cases"])]
                      for name, suite in sorted(model["suites"].items())))
    yield (f"The pinned build installs {info['installedHeaders']} headers declaring "
           f"{info['installedDeclarations']} functions. The public include reaches "
           f"{info['publicFunctions']} declarations, including transitive headers and expanded "
           "GridFS accessors. The separate OpenSSL implementation header is outside this count. "
           "Declarations alone do not establish link availability in a particular build.")
    yield ""
    yield ("Each explicitly modeled call counts once, even if the driver rejects it locally or sends "
           "multiple commands. Callback getters have separate counts for results checked inside a "
           "callback. Incidental adapter calls receive no credit. Use `coverage --details` "
           "for each declaration, its source location and counts by profile.")
    yield ""
    headers = defaultdict(Counter)
    selected = Counter()
    for item in data["publicFunctions"].values():
        headers[item["header"]][item["selection"]] += 1
        selected[item["selection"]] += 1
    yield (f"Of the public declarations, {selected['deployment']} have deployment calls, "
           f"{selected['local']} more have only local calls, {selected['open']} callable declarations "
           f"have no check and {selected['declaration-only']} deprecated names have no symbol in the "
           "pinned builds. The driver action verifies both types and linkage.")
    yield ""
    yield from table(["Header", "Deployment", "Local only", "Open", "Declaration only"],
                     ([f"`{name}`", c["deployment"], c["local"], c["open"], c["declaration-only"]]
                      for name, c in sorted(headers.items())))
