"""Extract only the synthetic variables from the public handshake examples."""

import re


SOURCE = "drivers/mongodb-handshake/tests/README.md"
HANDSHAKE = "drivers/mongodb-handshake/handshake.md"


def tables(text, test, count):
    start = text.index("### Test " + str(test) + ":")
    end = text.index("\n##", start)
    data = text[start:end]
    headings = list(re.finditer(r"^(\d+)\. ", data, re.M))
    if [int(m[1]) for m in headings] != list(range(1, count + 1)):
        raise ValueError("review handshake test cases")
    for i, match in enumerate(headings, 1):
        body = data[match.start():headings[i].start() if i < count else len(data)].rstrip()
        first = text.count("\n", 0, start + match.start()) + 1
        variables = {}
        for key, value, times in re.findall(r"\| `([A-Z_]+)` +\| `([^`]+)`(?: repeated (\d+) times)? *\|", body):
            if key in variables or int(times or 1) > 512:
                raise ValueError("review environment variables")
            variables[key] = value * int(times or 1)
        yield {"source": SOURCE, "first": first, "last": first + len(body.splitlines()) - 1,
               "test": test, "case": i, "variables": variables}


def providers(docs):
    from mongo80 import handshake_env
    rows = list(tables(docs[SOURCE], 1, 9))
    for row, plan in zip(rows, handshake_env.histories()[:9], strict=True):
        if tuple(row["variables"].items()) != plan.variables:
            raise ValueError(f'review environment case {row["case"]}')
    return rows


def agents(docs):
    from mongo80 import handshake_env as model
    order = re.findall(r"^\| \d+ +\| `([A-Z_]+)` +\| `([a-z_]+)` +\|", docs[HANDSHAKE], re.M)
    if tuple(order) != model.KNOWN:
        raise ValueError("review agent precedence")
    rows = list(tables(docs[SOURCE], 3, 14))
    text = docs[SOURCE].splitlines()
    for row, env in zip(rows, model.agent_inputs(), strict=True):
        # Cases 7–13 describe the variable in prose. The other cases
        # have literal input tables.
        index = row["case"]
        if 7 <= index <= 13:
            body = " ".join(" ".join(text[row["first"]-1:row["last"]]).split())
            phrase = {7: "`true` with one leading and one trailing space",
                      8: "`Claude-Code_2-1-238_Agent` with one leading and one trailing space",
                      9: "100 `a` characters", 10: "63 `a` characters followed by `é`",
                      11: "an empty string", 12: "(three spaces)", 13: "No agent variables."}[index]
            if phrase not in body:
                raise ValueError(f"review generic agent case {index}")
            row["variables"] = env
        if tuple(row["variables"].items()) != tuple(env.items()):
            raise ValueError(f"review agent case {index}")
        row["agent"] = model.agent(env)
    return rows


def updates(docs):
    from mongo80 import metadata_updates
    source = docs[SOURCE]
    begin = source.index("## Client Metadata Update Prose Tests")
    sections = list(re.finditer(r"^### Test (\d+):", source[begin:], re.M))
    sizes = (4, 4, 7, 1, 1, 1, 3, 3, 1, 12, 3)
    if tuple(int(m[1]) for m in sections) != tuple(range(1, len(sizes) + 1)):
        raise ValueError("review metadata update test headings")

    def cells(line):
        values = re.split(r"(?<!\\)\|", line.strip()[1:-1])
        for v in values:
            v = v.strip().strip("~`").replace("\\|", "|")
            yield {"null": None, '""': ""}.get(v, v)

    def triples(text):
        options = re.findall(r"\(([^()]+)\)", text)
        for option in options:
            args = [v.strip("`") for v in option.split(", ")]
            if len(args) == 2:
                args.append("null")
            yield [None if v == "null" else v for v in args]

    rows = []
    for n, heading in enumerate(sections, 1):
        start = begin + heading.start()
        end = begin + sections[n].start() if n < len(sections) else len(source)
        block = source[start:end].rstrip()
        first = source.count("\n", 0, start) + 1
        last = first + len(block.splitlines()) - 1
        if n != 9 and ("1ms" not in block or "5ms" not in block):
            raise ValueError("review idle metadata setup")
        options, cases = [], []
        for line in block.splitlines():
            if not line.strip().startswith("|"):
                continue
            key, *values = cells(line)
            if key in ("name", "version", "platform"):
                if key != ("name", "version", "platform")[len(options) % 3] or len(values) != 1:
                    raise ValueError("metadata option order")
                options.extend(values)
            elif key.isdecimal():
                cases.append((int(key), values))
        fixed = [options[i:i+3] for i in range(0, len(options), 3)]
        size = sizes[n-1]
        repeats = 2 if n in (7, 8) else 0 if n in (4, 5, 6, 9) else 1
        if [i for i, _ in cases] != list(range(1, size+1)) * repeats:
            raise ValueError("review metadata parameters")
        if n == 11:
            fixed = [re.findall(r"^-?\s*- (?:name|version|platform): `([^`]+)`", block, re.M)]
        for case in range(1, size + 1):
            item = {"source": SOURCE, "first": first, "last": last, "test": n, "case": case}
            initial = None
            if n in (1, 2, 3):
                before, = fixed
                initial = before if n == 1 else None
                phases = [[] if initial else [before], [cases[case-1][1]]]
            elif n in (4, 5, 6):
                initial = fixed[0] if n in (5, 6) else None
                phases = [[option] for option in fixed]
                if initial:
                    phases[0] = []
            elif n in (7, 8):
                before, after = cases[case-1][1], cases[size+case-1][1]
                initial = before if n == 8 else None
                phases = [[] if initial else [before], [after]]
                if case == 1:
                    item["struck"] = True
            elif n == 9:
                phases = [[]]
            elif n == 10:
                _, appended, name, version = cases[case-1][1]
                phases = [[], list(triples(appended))]
                item["expected"] = {"name": name, "version": version}
            else:
                initial, = fixed
                phases = [[], [cases[case-1][1][1:]]]
            rows.append({**item, "initial": initial, "phases": phases})
    metadata_updates.histories(rows)
    return rows
