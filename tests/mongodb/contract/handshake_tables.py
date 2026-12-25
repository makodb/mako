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
