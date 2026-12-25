"""Bind the UUID test plan's literal BSON vectors to codec programs."""

import re

from mongo80 import uuid_binary as model
from mongo80.terms import require


def cases(docs):
    lines = docs[model.SOURCE].splitlines()
    require(f'"{model.VALUE}"' in lines[174], "published UUID value")
    # Each position is the line with the literal hex, immediately after its subtype.
    locations = {"standard": (181, 184, 200, 243), "javaLegacy": (187, 208, 231),
                 "csharpLegacy": (190, 214, 235), "pythonLegacy": (193, 220, 239)}
    inputs = {i + 1 for i, text in enumerate(lines) if 174 <= i + 1 <= 278 and re.search(r'"[0-9A-F]{32}"', text)}
    require(inputs == {n for sites in locations.values() for n in sites}, "UUID vector positions")
    result = []
    for name, positions in locations.items():
        binary = model.vector(name)
        for n in positions:
            require(re.search(fr"subtype (?:(?:is )?equal to )?{binary.subtype} ", lines[n - 2]) and
                    f'"{binary.data.hex().upper()}"' in lines[n - 1], f"UUID example line {n}")
        result.append({"source": model.SOURCE, "setting": name, "lines": list(positions),
                       "subtype": binary.subtype, "payload": binary.data.hex(),
                       "local": "bson-uuid-" + name, "write": "uuid_write_" + name,
                       "read": [p.name for p in model.histories() if p.name.startswith("uuid_read_" + name + "_")]})
    return result
