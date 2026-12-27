"""Bounded regular languages for the documented query and expression examples."""

from dataclasses import dataclass

from .terms import Number, Regex, Symbol, require


OPS = {"$regexFind", "$regexFindAll", "$regexMatch"}


@dataclass(frozen=True)
class Template:
    body: str
    captures: tuple


def template(pattern):
    """Remove group delimiters, retaining their open-order spans in the match."""
    body, groups, stack = [], [], []
    for ch in pattern:
        if ch == "(":
            require(len(groups) < 8, "at most eight captures")
            stack.append((len(groups), len(body)))
            groups.append(None)
        elif ch == ")":
            require(stack, "balanced capture")
            i, start = stack.pop()
            if start < len(body):
                groups[i] = (start, len(body))
        else:
            require(ch.isprintable() and ch not in r"\^$[]{}+?*|", "printable literal or dot")
            body.append(ch)
    require(not stack and body, "nonempty match and closed groups")
    return Template("".join(body), tuple(groups))


def variants(pattern, limit):
    # The capture example (C(ar)*)ol has one repeated literal group. Expand
    # from longest to shortest, retaining only its final capture if repeated.
    require("()" not in pattern and pattern.count("*") <= 1, "nonempty groups and one repetition")
    if "|" in pattern:
        require(pattern.count("|") == 1 and "*" not in pattern, "one binary choice")
        split = pattern.index("|")
        start, end = pattern.rfind("(", 0, split), pattern.find(")", split)
        options = (pattern[start + 1:split], pattern[split + 1:end])
        require(0 <= start < split < end and all(s.isalnum() for s in options),
                "literal choice within a capture")
        return [template(pattern[:start + 1] + part + pattern[end:]) for part in options]
    if "*" not in pattern:
        return [template(pattern)]
    end = pattern.index("*") - 1
    start = pattern.rfind("(", 0, end)
    require(0 <= start < end and pattern[end] == ")" and pattern[start + 1:end].isalnum(),
            "one repeated literal group")
    part = pattern[start + 1:end]
    before, after = pattern[:start], pattern[end + 2:]
    empty = template(before + "()" + after)
    maximum = max(0, limit - len(empty.body)) // len(part)
    return [template(before + part * n + "(" + part + ")" + after)
            for n in reversed(range(maximum))] + [empty]


def compile_pattern(source, options, limit):
    require(type(source) is str and 0 < len(source) <= 96 and type(options) is str
            and set(options) <= set("imsx") and len(set(options)) == len(options),
            "bounded pattern and distinct i m s x flags")
    if "x" in options:
        require(source.isascii() and "\v" not in source, "ASCII extended pattern without vertical tabs")
        source = "".join(c for line in source.split("\n") for c in line.partition("#")[0]
                         if c not in " \t\r\f")
    if "i" in options:
        require(source.isascii(), "ASCII case-insensitive pattern")
        source = source.lower()
    body = source.removeprefix("^").removesuffix("$")
    return source.startswith("^"), source.endswith("$"), variants(body, limit)


def scan(text, pattern, flags):
    require(type(text) is str and len(text) <= 256, "bounded string input")
    start, end, forms = compile_pattern(pattern, flags, len(text))
    require(not end or not text.endswith("\n") or "m" in flags, "unambiguous end assertion")
    require("i" not in flags or text.isascii(), "ASCII case-insensitive input")
    subject = text.lower() if "i" in flags else text
    at = 0
    while at < len(text):
        if start and at and ("m" not in flags or text[at - 1] != "\n"):
            at += 1
            continue
        for form in forms:
            stop = at + len(form.body)
            if stop > len(text) or end and stop != len(text) and ("m" not in flags or text[stop] != "\n"):
                continue
            if all((c == "." and ("s" in flags or subject[at + i] != "\n")) or c == subject[at + i]
                   for i, c in enumerate(form.body)):
                yield {"match": text[at:stop], "idx": Number(at, integral=True),
                       "captures": [None if span is None else text[at + span[0]:at + span[1]]
                                    for span in form.captures]}
                at = stop
                break
        else:
            at += 1


def query(arg, options, rules):
    if type(arg) is Regex:
        require(not (arg.options and options), "one query option source")
        rules.add("wire.regex")
        options, arg = arg.options or options, arg.pattern
    compile_pattern(arg, options, 0)
    rules.add("query.regex")

    def matches(text):
        if type(text) is Symbol:
            text = text.text
        if type(text) is Regex:
            return text.pattern == arg and text.options == options
        return type(text) is str and next(scan(text, arg, options), None) is not None

    return matches


def calculate(op, arg, evaluate, rules):
    from .expressions import ExpressionFailure
    from .query import fields

    fields(arg, ["input", "regex"], ["options"])
    text, pattern = evaluate(arg["input"]), evaluate(arg["regex"])
    flags = evaluate(arg.get("options", ""))
    if type(pattern) is Regex:
        rules.add("wire.regex")
        require(set(pattern.options) <= set("im") and type(flags) is str, "i and m on a BSON pattern")
        require(not (pattern.options and "options" in arg and not flags), "explicitly empty duplicate option source")
        if pattern.options and flags:
            raise ExpressionFailure("regex.conflict")
        if flags:
            rules.add("regex.external")
        pattern, flags = pattern.pattern, pattern.options or flags
    matches = list(scan(text, pattern, flags))
    rules.add("regex.literal")
    if flags:
        rules.add("regex.options")
    if op == "$regexMatch":
        return bool(matches)
    require(op in ("$regexFind", "$regexFindAll"), "regex observation")
    if matches and matches[0]["captures"]:
        rules.add("regex.captures")
    if op == "$regexFindAll":
        return matches
    return matches[0] if matches else None


def replace_word(text, pattern, replacement, rules):
    require(type(text) is str and type(replacement) is str and text.isascii()
            and all(ch.isalpha() or ch == " " for ch in text), "space-separated ASCII words")
    require(pattern.pattern.startswith(r"\b") and pattern.pattern.endswith(r"\b") and not pattern.options
            and pattern.pattern[2:-2].isascii() and pattern.pattern[2:-2].isalpha(),
            "bounded whole-word pattern")
    rules.update(("wire.regex", "text.replace_pattern"))
    words = text.split(" ")
    wanted = pattern.pattern[2:-2]
    if wanted in words:
        words[words.index(wanted)] = replacement
    return " ".join(words)
