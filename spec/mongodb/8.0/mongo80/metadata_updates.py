"""Client metadata updates observed on successive application connections."""

from .driver_helpers import Program
from .pool_events import Check
from .terms import Bind, Distance, Kind, Ref, require


SUITE = "metadata-updates"
NAME = "PyMongo"
VERSION = "4.20.3"
IDENTITY = {"<driver-name>": NAME, "<driver-version>": VERSION}
INITIAL = "client.helper_metadata_initial"
SUCCESSIVE = "client.helper_metadata_successive"
DUPLICATE = "client.helper_metadata_duplicate"
EMPTY = "client.helper_metadata_empty"
PRESSURE = "client.helper_metadata_pressure"
ALIGN = "client.helper_metadata_alignment"
INVALID = "client.helper_metadata_delimiter"
RULES = (INITIAL, SUCCESSIVE, DUPLICATE, DUPLICATE, DUPLICATE, DUPLICATE,
         EMPTY, EMPTY, PRESSURE, ALIGN, INVALID)


def expand(info):
    return [IDENTITY.get(v, v) for v in info]


def append(wrappers, info):
    require(len(info) == 3 and all(v is None or type(v) is str for v in info), "driver info triple")
    if any("|" in value for value in info if value):
        return False
    record = tuple(v or "" for v in info)
    if record not in wrappers:
        wrappers.append(record)
    return True


def fields(wrappers, first):
    prefix = Bind("basePlatform", Kind.NONEMPTY) if first else Ref("basePlatform", Kind.NONEMPTY)
    return {"name": "|".join([NAME, *(w[0] for w in wrappers)]),
            "version": "|".join([VERSION, *(w[1] for w in wrappers)]),
            "platform": [prefix, *(w[2] for w in wrappers if w[2])],
            "otherFieldsUnchanged": True, "clientBytes": Distance(5, 512)}


def program(row):
    n, index = row["test"], row["case"]
    wrappers = []
    initial = expand(row["initial"]) if row["initial"] else None
    require(initial is None or append(wrappers, initial), "valid constructor metadata")
    phases = [[expand(info) for info in group] for group in row["phases"]]
    application, updates = [], []
    for i, group in enumerate(phases):
        updates.append([append(wrappers, info) for info in group])
        application.append(fields(wrappers, i == 0))
    if "expected" in row:
        for key, template in row["expected"].items():
            expected = "|".join(expand(template.split("|")))
            require(application[-1][key] == expected, "published metadata alignment")
    request = {"initial": initial, "phases": phases, "idleMS": 1,
               "waitMS": 5, "afterErrorMS": 5, "command": {"ping": 1}}
    # One polling monitor, plus a fresh connection for every application call.
    expect = {"ping": [True] * len(phases), "appends": updates,
              "backpressure": ["2"] * (len(phases) + 1), "application": application}
    step = Check("ping", request, (RULES[n-1],), expect)
    return Program(f"helper_metadata_update_{n}_{index}", (step,), "standalone", SUITE, 100*n + index)


def histories(rows):
    return [program(row) for row in rows]
