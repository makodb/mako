"""Evaluate the six direct driver prose tests using the pinned list."""

import re

from mongo80.public_suffix import ListRules


DIRECT = "drivers/public-suffix-list/tests/README.md"
DATA = "drivers/public-suffix-list/public_suffix_list.dat"


def extract(docs):
    source = docs[DIRECT]
    rules = ListRules(docs[DATA])
    found = list(re.finditer(r'`is_public_suffix\("([^"]+)"\) -> (true|false)`', source))
    if len(found) != 13 or len(rules.entries) != 10334:
        raise ValueError("review public suffix tests or list")
    for match in found:
        domain, expected = match.groups()
        answer = rules.lookup(domain)
        if answer["public"] != (expected == "true"):
            raise ValueError(f"public suffix mismatch for {domain}")
        location = 1 + source.count("\n", 0, match.start())
        yield {"source": DIRECT, "first": location, "last": location,
               "domain": domain, "list": DATA, **answer}
