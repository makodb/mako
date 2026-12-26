"""Check complete log records without retaining the message or attributes."""

from json import loads


def valid_record(raw):
    if type(raw) is not str or not raw.startswith("{"):
        return False
    try:
        item = loads(raw)
    except (ValueError, RecursionError):
        # The command may truncate very long serialized log messages.
        return len(raw.encode("utf-8")) >= 1024 and raw.startswith('{"t":')
    return valid_fields(item)


def valid_fields(item):
    if type(item) is not dict or type(item.get("t")) is not dict:
        return False
    when = item["t"].get("$date")
    return (type(when) is str and bool(when)
            and item.get("s") in ("I", "W", "E", "F", "D1", "D2", "D3", "D4", "D5")
            and type(item.get("id")) is int
            and all(type(item.get(key)) is str for key in ("msg", "ctx", "c")))


def concern_entries(lines, name, comment):
    """Select operation attributes, excluding request echoes and other connections' tags."""
    for line in lines:
        if comment not in line:
            continue
        try:
            record = loads(line)
        except (ValueError, RecursionError):
            # Truncation cannot provide positive evidence.
            continue
        if not valid_fields(record) or type(record.get("attr")) is not dict:
            continue
        attrs = record["attr"]
        command = attrs.get("command")
        if (type(command) is dict and next(iter(command), None) == name
                and command.get("comment") == comment and "writeConcern" in attrs):
            yield attrs


def _fields(pairs):
    item = dict(pairs)
    if len(item) != len(pairs):
        raise ValueError("duplicate log field")
    return item


def command_parameter(k, value, actual):
    """Check the registered binary comment in Relaxed Extended JSON, including its subtype."""
    from base64 import b64encode
    from .terms import Binary
    if k != "comment" or type(value) is not Binary:
        return type(actual) is type(value) and actual == value
    encoded = b64encode(value.data).decode("ascii")
    return any(actual == {"$binary": {"base64": encoded, "subType": subtype}}
               for subtype in (f"{value.subtype:x}", f"{value.subtype:02x}"))


def diagnostic_commands(lines, expected):
    """Match the entire ordered find / logRotate sequence on a private process."""
    matched = 0
    for line in lines:
        try:
            record = loads(line, object_pairs_hook=_fields)
        except (ValueError, RecursionError):
            return False
        if not valid_fields(record):
            return False
        if record["id"] != 51803:
            continue
        attrs = record.get("attr")
        command = attrs.get("command") if type(attrs) is dict else None
        if type(command) is not dict:
            return False
        name = next(iter(command), None)
        if name not in ("find", "logRotate"):
            if "find" in command or "logRotate" in command:
                return False
            continue
        if (record["msg"] != "Slow query" or record["c"] != "COMMAND" or matched >= len(expected)
                or set(command).issuperset({"find", "logRotate"})):
            return False
        request = expected[matched]
        if (name != next(iter(request)) or ("comment" in command) != ("comment" in request)
                or any(k not in command or not command_parameter(k, v, command[k]) for k, v in request.items())):
            return False
        matched += 1
    return matched == len(expected)
