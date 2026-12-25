"""Join the C release's seed-list tests to the published DNS zone."""

import json
import re


PROSE = "drivers/initial-dns-seedlist-discovery/tests/README.md"
ROOT = "src/libmongoc/tests/json/initial_dns_seedlist_discovery"
RUNNER = "src/libmongoc/tests/test-mongoc-dns.c"


def zone(source):
    start = source.index("```dns\n")
    end = source.index("```", start + 6)
    records = {}
    for number, line in enumerate(source[start:end].splitlines(), source.count("\n", 0, start) + 1):
        if line.startswith(("Record ", "```")) or not line:
            continue
        owner, ttl, cls, kind, data = line.split(None, 4)
        if cls != "IN" or kind not in ("A", "SRV", "TXT") or ttl != "86400":
            raise ValueError(f"review DNS test zone line {number}")
        if kind == "SRV":
            port, host = data.split()
            record = {"target": host.removesuffix("."), "port": int(port)}
        elif kind == "TXT":
            if not re.fullmatch(r'"[^"]+"(?: +"[^"]+")*', data):
                raise ValueError("review TXT fragments")
            record = {"strings": re.findall(r'"([^"]+)"', data)}
        else:
            if data != "127.0.0.1":
                raise ValueError("non-loopback fixture")
            record = {"address": data}
        record.update(source=PROSE, line=number, ttl=int(ttl), kind=kind)
        records.setdefault(owner.removesuffix("."), []).append(record)
    return records


def extract(root):
    paths = sorted((root / ROOT).glob("*/*.json"))
    skipped = re.findall(r'\{"(mongodb\+srv://[^"]+)"', (root / RUNNER).read_text().split(
        "SKIPPED_DNS_TESTS[] = ", 1)[1].split(";", 1)[0])
    if len(paths) != 64 or len(skipped) != 1:
        raise ValueError("review initial DNS fixtures")
    for path in paths:
        data = path.read_text()
        case = json.loads(data)
        yield {"source": str(path.relative_to(root)), "first": 1, "last": len(data.splitlines()),
               "group": path.parent.name, "name": path.stem, "skip": case["uri"] in skipped, "test": case}


POLLING = "drivers/polling-srv-records-for-mongos-discovery/tests/README.md"


def polling(source):
    """Capture the published SRV changes before applying the prose operations."""
    headings = list(re.finditer(r"^#### (\d+)\. (.+)$", source, re.M))
    if [int(h[1]) for h in headings] != list(range(1, 16)):
        raise ValueError("review polling cases")
    for n, h in enumerate(headings, 1):
        first = source.count("\n", 0, h.start()) + 1
        end = headings[n].start() if n < len(headings) else len(source)
        body = source[h.start():end]
        changes = []
        for line, text in enumerate(body.splitlines(), first):
            if not text.startswith("_"):
                continue
            name, ttl, cls, kind, port, target = text.split()
            if (ttl, cls, kind) != ("86400", "IN", "SRV") or not target.endswith("."):
                raise ValueError(f"review polling SRV line {line}")
            changes.append({"service": name.removesuffix("."), "line": line, "ttl": int(ttl),
                            "target": target[:-1], "port": int(port)})
        if len(changes) != (1, 1, 2, 1, 2, 0, 0, 0, 1, 3, 2, 3, 2, 1, 1)[n - 1]:
            raise ValueError(f"review polling changes {n}")
        yield {"source": POLLING, "first": first, "last": first + len(body.rstrip().splitlines()) - 1,
               "case": n, "changes": changes}


def service_examples(docs):
    prefix = PROSE.removesuffix("README.md")
    cases = sorted(path for path in docs if path.startswith(prefix) and path.endswith(".json")
                   and path[len(prefix):].split("/")[0] in ("load-balanced", "replica-set", "sharded"))
    if len(cases) != 66:
        raise ValueError("review deployment DNS fixture set")
    for path in cases:
        group, file = path[len(prefix):].split("/")
        test = json.loads(docs[path])
        if set(test) - {"uri", "seeds", "numSeeds", "hosts", "numHosts", "options",
                        "parsed_options", "ping", "error", "comment"}:
            raise ValueError("review DNS specification fields")
        if not test["uri"].startswith("mongodb+srv://") or ("@" in test["uri"] and test.get("ping") is not False):
            raise ValueError("review DNS credential scope")
        yield {"source": path, "first": 1, "last": len(docs[path].splitlines()),
               "group": group, "name": file.removesuffix(".json"), "test": test}
