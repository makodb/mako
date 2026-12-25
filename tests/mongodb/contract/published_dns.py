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
