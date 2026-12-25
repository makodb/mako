"""Parser outcomes for option interactions, independent of reachable servers."""

from itertools import combinations, product

from .client import ClientHistory
from .terms import Contains, Long, Number
from .uri_parser import PROFILE, call, getter

PREFIX = "uri_constraints_"
BASE = "mongodb://host.example.test/"
KEYS = ("tlsInsecure", "tlsAllowInvalidCertificates", "tlsAllowInvalidHostnames",
        "tlsDisableOCSPEndpointCheck", "tlsDisableCertificateRevocationCheck")
CONFLICTS = frozenset(((0, 1), (0, 2), (0, 3), (0, 4), (1, 3), (1, 4), (3, 4)))
MODES = {"primary": 1, "secondary": 2, "primaryPreferred": 5, "secondaryPreferred": 6, "nearest": 10}


def program(name, text, rule, valid, *rest, warned=None):
    extra = {} if warned is None else {"warned": warned}
    if not valid:
        extra["invalidArgument"] = True
    start = call("uri_new_with_error", rule, inputs={"uri": text}, success=valid, hasError=not valid, **extra)
    tail = (*rest, call("uri_destroy", "dispose")) if valid else ()
    return ClientHistory(PREFIX + name, (start, *tail), profile=PROFILE)


def query(pairs):
    return BASE + "?" + "&".join(f"{k}={str(v).lower()}" for k, v in pairs)


def flags():
    for i, name in enumerate(KEYS):
        for value in (False, True):
            expected = Contains({name.lower(): value})
            yield program(f"single_{i}_{int(value)}", query([(name, value)]), "flag_single", True,
                          getter("options", "flag_single", expected))
    for i, j in combinations(range(len(KEYS)), 2):
        valid = (i, j) not in CONFLICTS
        for reverse, first, second in product((False, True), repeat=3):
            fields = [(KEYS[i], first), (KEYS[j], second)]
            if reverse:
                fields = [(k.swapcase(), v) for k, v in reversed(fields)]
            rule = "flag_pair" if valid else "flag_conflict"
            expected = Contains({k.lower(): v for k, v in fields})
            label = f"pair_{i}{j}_{int(reverse)}{int(first)}{int(second)}"
            yield program(label, query(fields), rule, valid, getter("options", rule, expected))


def aliases():
    for a, b in product(("tls", "ssl"), repeat=2):
        for first, second in product((False, True), repeat=2):
            text = query([(a, first), (b.upper(), second)])
            key = f"{a}_{b}_{int(first)}{int(second)}"
            equal = first == second
            rule = "alias_equal" if equal else "alias_conflict"
            yield program(key, text, rule, equal, getter("tls", rule, first))
            if a == b and not equal:
                # The C parser overwrites a duplicate of the same name before checking aliases.
                yield program("repeat_" + key, text, "alias_release", True,
                              getter("tls", "alias_release", second), warned=True)


def direct():
    for kind, base in (("single", BASE), ("two", "mongodb://a.example.test,b.example.test/"),
                       ("srv", "mongodb+srv://a.example.test/")):
        for active in (False, True):
            text = base + "?directConnection=" + str(active).lower()
            valid = kind == "single" or not active
            yield program(f"direct_{kind}_{int(active)}", text, "direct_seeds", valid,
                          getter("options", "direct_seeds", Contains({"directconnection": active})))


def staleness():
    for mode, seconds in product((None, "primary", "secondary"), (None, -1, 1, 89, 90, 120)):
        options = [] if mode is None else ["readPreference=" + mode]
        if seconds is not None:
            options.append("maxStalenessSeconds=" + str(seconds))
        text = BASE + ("?" + "&".join(options) if options else "")
        valid = mode == "secondary" or seconds in (None, -1)
        rule = "lag_enabled" if valid and seconds not in (None, -1) else "lag_default" if valid else "lag_primary"
        label = f"lag_{mode or 'default'}_{seconds if seconds is not None else 'absent'}"
        yield program(label, text, rule, valid, call("uri_get_read_prefs_t", rule),
                      call("read_prefs_get_mode", rule, value=MODES[mode or "primary"]),
                      call("read_prefs_get_max_staleness_seconds", rule,
                           value=Long(-1 if seconds is None else seconds)), warned=False)
    for seconds in (0, -2):
        text = BASE + f"?readPreference=nearest&maxStalenessSeconds={seconds}"
        yield program("lag_warn_" + str(seconds), text, "lag_warning", True,
                      call("uri_get_read_prefs_t", "lag_warning"),
                      call("read_prefs_get_mode", "lag_warning", value=MODES["nearest"]),
                      call("read_prefs_get_max_staleness_seconds", "lag_warning", value=Long(-1)), warned=True)
    yield program("lag_fraction", BASE + "?readPreference=secondary&maxStalenessSeconds=10.5", "lag_fraction", False)
    yield program("heartbeat", BASE + "?heartbeatFrequencyMS=500", "lag_period", True,
                  getter("options", "lag_period", Contains({"heartbeatfrequencyms": Number(500, True)})))


def histories():
    return [*flags(), *aliases(), *direct(), *staleness()]
