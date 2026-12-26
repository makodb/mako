"""Cross-reference numbered OIDC examples without claiming any external identity verdict."""

from pathlib import Path
import re


SOURCE = "drivers/auth/tests/mongodb-oidc.md"
C_TEST = "libmongoc/src/libmongoc/tests/test-mongoc-oidc.c"


def numbered(docs, root):
    from mongo80 import oidc, oidc_human
    lines = docs[SOURCE].splitlines()
    c = (Path(root) / C_TEST.removeprefix("libmongoc/")).read_text().splitlines()
    implementations = {}
    for n, line in enumerate(c, 1):
        if m := re.match(r"PROSE_TEST\((\d+), (\d+),", line):
            label = m[1] + "." + m[2]
            if label in implementations:
                raise ValueError("repeated C OIDC example")
            implementations[label] = n
    sections = [lines.index("## Machine Authentication Flow Prose Tests"),
                lines.index("## Human Authentication Flow Prose Tests"), len(lines)]
    profiles = {"machine": oidc.histories(), "human": oidc_human.histories()}
    names = {key: {p.name for p in plans} for key, plans in profiles.items()}
    alternate = {"1.1": "oidc-machine-0", "2.1": "oidc-machine-0",
                 "2.3": "oidc-prose-3-2", "4.1": "oidc-machine-2"}
    rows = []
    for i, flow in enumerate(profiles):
        start, end = sections[i:i + 2]
        found = []
        for n in range(start, end):
            if m := re.match(r"^(?:\*\*|#+ )(?:`\[callback-only\]` )?(\d+\.\d+) (.*)", lines[n]):
                found.append((n, m[1], m[2].removesuffix("**")))
        if len(found) != 17 or len({key for _, key, _ in found}) != 17:
            raise ValueError("review OIDC numbering")
        for index, (pos, number, title) in enumerate(found):
            limit = found[index + 1][0] if index + 1 < len(found) else end
            while limit > pos + 1 and (not lines[limit - 1].strip("_") or lines[limit - 1].startswith("#")):
                limit -= 1
            row = {"source": SOURCE, "first": pos + 1, "last": limit, "flow": flow,
                   "case": number, "heading": title, "profile": "loopback", "histories": []}
            if flow == "machine":
                row.update(cSource=C_TEST, cLine=implementations.pop(number))
                if number in ("5.1", "5.2"):
                    row.update(profile="azure", requires="Azure VM and provider integration")
                else:
                    row["histories"] = [alternate.get(number, "oidc-prose-" + number.replace(".", "-"))]
                if number == "2.3":
                    row["substitution"] = "The C credential requires an access value. The release substitutes a refused value."
            else:
                row["histories"] = [p.name for p in profiles[flow]
                                    if p.steps[0].request["case"].removesuffix("b") == number
                                    or (number == "1.7" and p.steps[0].request["case"] in oidc_human.CONSTRUCTORS)]
                if number == "1.7":
                    original = oidc_human.SRV + oidc_human.HOSTS
                    if not any(line.strip() == "`" + original + "`" for line in lines[pos:limit]):
                        raise ValueError("changed OIDC SRV fixture")
                    row["substitution"] = ("Original SRV URI and control with networking disabled. "
                                           "Separate loopback URI-only and callback inputs.")
            if (not row["histories"] and not row.get("requires")) or set(row["histories"]) - names[flow]:
                raise ValueError("missing OIDC protocol case")
            rows.append(row)
    if implementations:
        raise ValueError("C OIDC prose case without source")
    return rows
