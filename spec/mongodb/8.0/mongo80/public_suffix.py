"""Vendored public suffix algorithm and the C release's separate URI branch."""

from .client import ClientHistory
from .dns_srv import RESERVED
from .terms import TextIncludes, require
from .uri_parser import PROFILE, call, getter


SUITE = "dns-psl"
RULE = "psl_optional"


def canonical(domain):
    labels = domain.lower().split(".")
    require(all(labels) and not any(c in domain for c in "*!"), "suffix labels")
    return tuple(s if s.isascii() else "xn--" + s.encode("punycode").decode("ascii") for s in labels)


class ListRules:
    """Match whole labels, remembering which source line won."""

    def __init__(self, text):
        require(text.endswith("\n") and "\r" not in text, "LF-terminated suffix file")
        self.entries = {}
        for number, raw in enumerate(text[:-1].split("\n"), 1):
            marker = "!" if raw.startswith("!") else "*." if raw.startswith("*.") else ""
            require(not raw.startswith("//") and not any(c.isspace() for c in raw), "single suffix rule")
            labels = canonical(raw[len(marker):])
            require(marker != "!" or len(labels) > 1, "exception leaves a suffix")
            key = marker, labels
            require(key not in self.entries, "unique suffix rule")
            self.entries[key] = (raw, number)

    def lookup(self, domain):
        labels = canonical(domain)
        # Traverse shortest to longest. An exception overrides even a
        # longer ordinary match. A wildcard consumes exactly one label.
        result = labels[-1:], ("*", None)
        for start in reversed(range(len(labels))):
            tail = labels[start:]
            if ("!", tail) in self.entries:
                result = tail[1:], self.entries["!", tail]
                break
            if ("", tail) in self.entries:
                result = tail, self.entries["", tail]
            elif ("*.", tail[1:]) in self.entries:
                result = tail, self.entries["*.", tail[1:]]
        suffix, (rule, number) = result
        return {"suffix": ".".join(suffix), "rule": rule, "line": number, "public": suffix == labels}


def histories(rows):
    # The C driver explicitly omits the optional lookup. Match its
    # documented label count independently of the published PSL answers.
    service = "cluster.example.test"
    result = []
    for index, row in enumerate(rows):
        domain = row["domain"]
        require(row["public"] == (row["suffix"] == domain), "suffix example")
        uri = "mongodb+srv://" + service + "/?srvAllowedHostsSuffix=" + domain
        if "." in domain or domain in RESERVED:
            steps = (call("uri_new_with_error", RULE, inputs={"uri": uri}, hasError=False, warned=False),
                     getter("srv_hostname", RULE, service), call("uri_destroy", RULE))
        else:
            steps = (call("uri_new_with_error", RULE, inputs={"uri": uri, "inspectDiagnostics": True},
                          success=False, hasError=True, invalidArgument=True,
                          message=TextIncludes(("must contain at least two",))),)
        result.append(ClientHistory(f"dns_psl_{index}", steps, profile=PROFILE))
    return result
