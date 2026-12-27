"""Extract libmongoc's static unified runner exclusions without applying them."""

from collections import Counter
import json
import re


PATH = "src/libmongoc/tests/unified/runner.c"
START = "skipped_unified_test_t SKIPPED_TESTS[] = {"
LITERAL = r'"(?:[^"\\]|\\.)*"'
ENTRY = re.compile(r'\{(' + LITERAL + r'),\s*(' + LITERAL + r'|SKIP_ALL_TESTS)\s*\},(?:\s*//.*)?')


def parse(text):
    lines = text.splitlines()
    if lines.count(START) != 1:
        raise ValueError("missing unique unified runner skip table")
    selectors = []
    for line in range(lines.index(START) + 1, len(lines)):
        raw = lines[line].strip()
        if raw == "{0},":
            if line + 1 >= len(lines) or lines[line + 1].strip() != "};" or not selectors:
                raise ValueError("invalid runner skip sentinel")
            return selectors
        if not raw or raw.startswith("//"):
            continue
        match = ENTRY.fullmatch(raw)
        if not match:
            raise ValueError(f"unrecognized runner skip selector on line {line + 1}")
        file, test = match.groups()
        item = json.loads(file), None if test == "SKIP_ALL_TESTS" else json.loads(test)
        selectors.append((item, line + 1))
    raise ValueError("unterminated runner skip table")


def extract(root, rows):
    declarations = parse((root / PATH).read_text())
    selectors = {}
    for selector, line in declarations:
        selectors.setdefault(selector, line)
    counts = Counter()
    data = {}
    for row in rows:
        suite = row["suite"]
        if suite not in data:
            data[suite] = json.loads((root / "src/libmongoc/tests/json" / suite).read_text())
        document = data[suite]
        file = document["description"]
        test = document["tests"][row["testIndex"]]["description"]
        # The file selector takes priority over a single test selector.
        line = selectors.get((file, None)) or selectors.get((file, test))
        if line is not None:
            row["runnerSkipLine"] = line
            counts[line] += 1
    result = []
    for key, line in declarations:
        entry = {"line": line, "scope": "file" if key[1] is None else "case", "cases": counts[line]}
        if selectors[key] != line:
            entry["duplicateOf"] = selectors[key]
        result.append(entry)
    return result


def summarize(rows, selectors):
    counts, suites, sizes = Counter(), {}, Counter()
    totals = Counter()
    for row in rows:
        suite = row["suite"]
        sizes[suite] += 1
        if "runnerSkipLine" not in row:
            continue
        line = row["runnerSkipLine"]
        if type(line) is not int:
            raise ValueError("invalid runner exclusion source line")
        counts[line] += 1
        suites.setdefault(line, set()).add(suite)
        totals["cases"] += 1
        totals[row["gate"]] += 1
        totals["linked"] += int("history" in row)
    previous, original = 0, {}
    for entry in selectors:
        line = entry["line"]
        if (type(line) is not int or line <= previous or entry["scope"] not in ("file", "case")
                or type(entry["cases"]) is not int or counts.pop(line, 0) != entry["cases"]):
            raise ValueError("invalid runner skip table")
        if entry["scope"] == "file" and sum(sizes[s] for s in suites.get(line, ())) != entry["cases"]:
            raise ValueError("incomplete whole-file exclusion")
        totals["selectors"] += 1
        totals[entry["scope"]] += 1
        if "duplicateOf" in entry:
            first = entry["duplicateOf"]
            if type(first) is not int or original.get(first) != entry["scope"] or entry["cases"]:
                raise ValueError("invalid duplicate runner exclusion")
            totals["duplicates"] += 1
        else:
            original[line] = entry["scope"]
            totals["unmatched"] += int(entry["cases"] == 0)
        previous = line
    if counts:
        raise ValueError("unregistered runner exclusion")
    return dict(totals)
