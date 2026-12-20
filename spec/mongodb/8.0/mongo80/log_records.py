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
    if type(item) is not dict or type(item.get("t")) is not dict:
        return False
    when = item["t"].get("$date")
    return (type(when) is str and bool(when)
            and item.get("s") in ("I", "W", "E", "F", "D1", "D2", "D3", "D4", "D5")
            and type(item.get("id")) is int
            and all(type(item.get(key)) is str for key in ("msg", "ctx", "c")))
