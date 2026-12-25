"""Keep the two public PLAIN validation inputs out of the inventory and reports."""

import re


def cases(docs):
    from mongo80 import plain_validation as model
    text = docs[model.SOURCE]
    blocks = list(re.compile(r"```javascript\n(.*?)```", re.S).finditer(text, text.index("## Prose Tests")))
    selected = []
    for i, (block, field) in enumerate(zip(blocks, model.FIELDS, strict=True), 1):
        actual = {k: v.replace("\\0", "\0") for k, v in re.findall(r'(\w+): "([^"]*)"', block[1])}
        expected = model.options(field)
        if (actual != {"mechanism": expected["authMechanism"], **{k: expected[k] for k in model.FIELDS}}
                or model.MESSAGE not in text[:block.start()]):
            raise ValueError("review PLAIN option validation cases")
        first = text.count("\n", 0, block.start()) + 1
        selected.append({"source": model.SOURCE, "first": first, "last": first + block[0].count("\n"),
                         "case": i, "field": field, "offset": actual[field].index("\0")})
    return selected
