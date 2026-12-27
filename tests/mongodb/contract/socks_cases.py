"""Extract the SOCKS table without copying credentials into reports or plans."""

import re
from urllib.parse import parse_qsl, urlsplit


def rows(docs):
    from mongo80 import socks_prose as model
    text = docs[model.SOURCE]
    pair, = re.findall(r"--auth ([^:\s]+):([^\x60\s]+)", text)
    result = []
    for line, raw in enumerate(text.splitlines(), 1):
        m = re.fullmatch(r"\| \x60(mongodb://[^\x60]+)\x60\s+\| \((fails|succeeds)\)\s+\|", raw)
        if not m:
            continue
        parsed = urlsplit(m[1])
        items = parse_qsl(parsed.query, keep_blank_values=True, strict_parsing=True)
        params = dict(items)
        direct = parsed.netloc == "<mappedhost>"
        port = params.pop("proxyPort")
        if (parsed.path != "/" or parsed.fragment or parsed.netloc not in {"<mappedhost>", "<replicaset>"}
                or port not in ("1080", "1081") or params.pop("proxyHost") != "localhost"
                or params.pop("directConnection", None) != ("true" if direct else None)
                or len(items) != len(dict(items))):
            raise ValueError("review changed SOCKS connection string")
        credential = "absent"
        if params:
            if set(params) != {"proxyUsername", "proxyPassword"} or not all(params.values()):
                raise ValueError("review changed proxy credential combination")
            supplied = params["proxyUsername"], params["proxyPassword"]
            credential = "accepted" if supplied == pair else "unrecognized"
        number = len(result) + 1
        if (direct, port == "1080", credential) != model.TABLE[number - 1]:
            raise ValueError("driver prose and SOCKS inputs disagree")
        programs = [p for p in model.histories() if p.index == number]
        if any((p.steps[0].expect.fields["result"] == "ok") != (m[2] == "succeeds") for p in programs):
            raise ValueError("review changed hello outcome in proxy source")
        result.append({"source": model.SOURCE, "line": line, "row": number,
                       "direct": direct, "protected": port == "1080", "credential": credential,
                       "histories": [p.name for p in programs]})
    if len(result) != len(model.TABLE):
        raise ValueError("incomplete SOCKS table")
    return result
