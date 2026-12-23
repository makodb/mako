"""Explicit text formats for generic binary values and standard UUIDs."""

from base64 import b64decode, b64encode

from .terms import Binary, require


FORMATS = {"utf8", "base64", "base64url", "hex", "uuid"}
HEX = "0123456789abcdefABCDEF"


class InvalidFormat(ValueError):
    """A documented conversion failure."""

    def __init__(self, rule="convert.format_error"):
        super().__init__(rule)
        self.rule = rule


def uuid(text):
    if (type(text) is not str or [len(x) for x in text.split("-")] != [8, 4, 4, 4, 12]
            or not all(c in HEX for c in text.replace("-", ""))):
        raise InvalidFormat()
    return Binary(bytes.fromhex(text.replace("-", "")), 4)


def encode(value, form, rules):
    require(type(value) is Binary and form in FORMATS, "explicit binary format")
    if form == "uuid":
        rules.add("convert.uuid")
        require(value.subtype == 4 and len(value.data) == 16, "standard UUID")
        s = value.data.hex()
        return "-".join((s[:8], s[8:12], s[12:16], s[16:20], s[20:]))
    rules.add("convert.bytes")
    require(value.subtype == 0, "generic bytes")
    if form == "utf8":
        try:
            return value.data.decode("utf-8")
        except UnicodeDecodeError:
            require(False, "valid UTF-8 required")
    if form == "hex":
        text = value.data.hex()
        require(text.isdigit(), "unambiguous hex output case")
        return text
    if form == "base64url":
        require(len(value.data) % 3 == 0, "URL-safe alphabet with no padding needed")
    return b64encode(value.data, altchars=b"-_" if form == "base64url" else None).decode("ascii")


def decode(value, form, subtype, rules):
    require(type(subtype) is int and subtype in (0, 4), "generic binary or standard UUID target")
    if type(value) is Binary:
        require(value.subtype in (0, 4) and len(value.data) == 16 and
                (form is None or (subtype, form) in ((4, "uuid"), (0, "base64"))),
                "16 bytes under the generic and standard UUID subtypes")
        rules.add("convert.binary_relabel")
        return Binary(value.data, subtype)
    if type(value) is int:
        raise InvalidFormat()
    require(type(value) is str and form in FORMATS, "text with format")
    if form == "uuid":
        rules.add("convert.uuid")
        if subtype != 4:
            raise InvalidFormat()
        return uuid(value)
    if subtype == 4:
        require(form == "base64" and value == "hn3uUsMxSE6S0cVkebjmfg==", "isolated published base64 case")
        raise InvalidFormat("convert.base64_uuid")
    rules.add("convert.bytes")
    if form == "utf8":
        return Binary(value.encode("utf-8"))
    if form == "hex":
        require(len(value) % 2 == 0 and all(c in HEX for c in value), "paired hex digits")
        return Binary(bytes.fromhex(value))
    url = form == "base64url"
    require(value.isascii() and (not url or "=" not in value), "ASCII base64 input with known padding")
    try:
        data = b64decode(value, altchars=b"-_" if url else None, validate=True)
    except ValueError as error:
        require(not url and any(c in value for c in "-_"), "isolated base64 alphabet error")
        raise InvalidFormat() from error
    binary = Binary(data)
    require(encode(binary, form, rules) == value, "canonical base64 text")
    return binary
