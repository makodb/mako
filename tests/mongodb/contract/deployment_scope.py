"""Edition and hosting notices for the pinned command pages.

The names of the environment includes describe pieces of a list.
Only the included text distinguishes an entry from a restriction.
"""

from collections import Counter
from pathlib import Path
import re

# Preserve the literal include on each command as well as the resolved
# fragment. These three command pages use a different suffix from the
# file in the manual tree. No general suffix substitution is allowed.
SUFFIX_REVIEW = {"abortMoveCollection", "abortUnshardCollection", "moveCollection"}
ATLAS_SEARCH = {"createSearchIndexes", "dropSearchIndex", "updateSearchIndex"}
AUDIT = {"getAuditConfig", "setAuditConfig", "logApplicationMessage"}
TRANSITIONS = {"transitionFromDedicatedConfigServer", "transitionToDedicatedConfigServer"}
ENVIRONMENT_PREFIX = "fact-environments-"
CLAUSES = {
    "onprem-only": ("self-managed", ("MongoDB Enterprise", "MongoDB Community")),
    "atlas-only": ("atlas", ("fully managed service",)),
    "atlas-support-all": ("all tiers", ("supported in all {+atlas+} clusters.",)),
    "atlas-support-limited-all": ("limited", ("limited support in all {+atlas+} clusters.",)),
    "atlas-support-limited-free": ("limited on M0 and Flex", ("limited support in M0 and {+flex-clusters+}.",)),
    "atlas-support-no-free": ("unsupported on M0 and Flex", ("not supported in M0 and {+flex-clusters+}.",)),
    "atlas-support-no-m10": ("unsupported on M10+", ("not supported in M10+ clusters.",)),
    "no-atlas-support": ("unsupported", ("not supported in {+atlas+} clusters.",)),
    "edit-shards-atlas-compatibility": ("unsupported", ("not supported in `{+atlas+}",)),
    "atlas-search-commands/atlas-only-db-command": ("Atlas only", ("only be run", "MongoDB Atlas")),
}


def anchor(docs, path, text):
    page = docs.get(path, "")
    match = re.search(r"\s+".join(map(re.escape, text.split())), page)
    if not match:
        raise ValueError(f"missing deployment evidence in {path}")
    return f"{path}#L{page.count(chr(10), 0, match.start()) + 1}"


def extract(docs, path, removed):
    name = Path(path).stem
    page = docs[path]
    evidence = []
    labels = set()
    for line, text in enumerate(page.splitlines(), 1):
        match = re.fullmatch(r"\s*\.\. include:: /includes/(\S+)\s*", text)
        if not match:
            continue
        raw = match[1]
        stem = raw.removesuffix(".rst")
        if not (stem.startswith(ENVIRONMENT_PREFIX) or stem in CLAUSES):
            continue
        if raw.endswith(".txt") and name in SUFFIX_REVIEW and raw == ENVIRONMENT_PREFIX + "atlas-support-no-free.txt":
            stem = raw[:-4]
        key = stem.removeprefix(ENVIRONMENT_PREFIX)
        if key not in CLAUSES:
            raise ValueError(f"unreviewed environment include {raw}")
        source = "manual/includes/" + stem + ".rst"
        label, terms = CLAUSES[key]
        if label in labels:
            raise ValueError(f"duplicate environment include for {name}")
        labels.add(label)
        evidence.append({"clause": label, "directive": f"{path}#L{line}", "include": raw,
                         "locations": [anchor(docs, source, term) for term in terms]})

    override = []
    if name == "unshardCollection":
        override.append(anchor(docs, path, "This task is not available on the {+atlas+} Free or Flex Tiers."))
        labels.add("unsupported on M0 and Flex")
    listed = "self-managed" in labels
    hosted = "atlas" in labels
    notices = labels - {"self-managed", "atlas"}
    if len(notices) > 1:
        raise ValueError(f"conflicting hosting notices on {name}")
    atlas = next(iter(notices), "listed" if hosted else "unspecified")
    if ((atlas == "Atlas only") != (name in ATLAS_SEARCH)
            or listed != (name not in TRANSITIONS | ATLAS_SEARCH)
            or hosted != (atlas not in ("Atlas only", "unspecified", "unsupported"))):
        raise ValueError(f"review deployment list for {name}")

    if removed:
        scope = "removed"
        override.append(anchor(docs, path, "Removed in MongoDB " + removed + "."))
    elif name in AUDIT:
        scope = "Enterprise auditing"
        override.append(anchor(docs, "manual/core/auditing.txt", "MongoDB Enterprise includes an auditing facility"))
    elif name in ATLAS_SEARCH:
        scope = "search service"
    elif name in TRANSITIONS:
        scope = "config server transition"
        override.append(anchor(docs, path, "connect to :binary:`~bin.mongos` and use the :term:`admin database`"))
        override.append(anchor(docs, path, "set to at least ``8.0``"))
    else:
        scope = "self-managed"
    return {"scope": scope, "selfManagedListed": listed, "atlasNotice": atlas,
            "fragments": evidence, "specificEvidence": override}


def summarize(commands):
    scope = Counter()
    atlas = Counter()
    corrected = set()
    for row in commands:
        item = row["deployments"]
        scope[item["scope"]] += 1
        atlas[item["atlasNotice"]] += 1
        if any(f["include"].endswith(".txt") for f in item["fragments"]):
            corrected.add(row["command"])
    if corrected != SUFFIX_REVIEW:
        raise ValueError("review command include suffixes")
    return {"scopes": dict(sorted(scope.items())), "atlasNotices": dict(sorted(atlas.items())),
            "reviewedSuffixes": sorted(corrected)}


def targets_router(step, site):
    from mongo80 import ddl_backup, owners, replica, reshard_recovery, routed_isolation, session_preference, voters

    if site["profile"] == replica.VOTERS:
        return (site["history"] in (reshard_recovery.NAME, ddl_backup.NAME, routed_isolation.NAME, session_preference.INIT)
                and isinstance(step, voters.MemberStep) and step.via == "router")
    return (site["profile"] in replica.ROUTED and not step.on_member
            and not isinstance(step, owners.DataStep))


def bind(name, item, requests, outcome):
    """Cross-reference the actual response predicates in the selected profiles."""
    by_profile = {}
    for step, site in requests:
        profile = site["profile"]
        kind = outcome(step.expect)
        group = by_profile.setdefault(profile, {})
        entry = group.setdefault(kind, {"count": 0, "example": site})
        entry["count"] += 1
        if item["scope"] == "removed":
            raise ValueError(f"request for removed command {name}")
        if item["scope"] == "Enterprise auditing" and kind != "error":
            raise ValueError(f"unexpected enabled auditing in Community for {name}")
        if item["scope"] == "search service" and kind != "error" and profile != "search-peer":
            raise ValueError(f"unexpected search success without the service for {name}")
        if item["scope"] == "config server transition" and kind != "error" and not targets_router(step, site):
            raise ValueError(f"unexpected direct config server transition for {name}")
    return {**item, "outcomesByProfile": dict(sorted(by_profile.items()))}
