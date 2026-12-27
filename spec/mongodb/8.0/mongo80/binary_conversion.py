"""Binary text formats and the 8.0.38 conversion target restrictions."""

from base64 import b64decode, b64encode

from .terms import Binary, require


FORMATS = {"utf8", "base64", "base64url", "hex", "uuid", "auto"}
RESTRICTED = {2: 13016800, 6: 13016801, 7: 12910300}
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
    from .expressions import ExpressionFailure
    if form is None:
        raise ExpressionFailure("convert.missing_format", 4341115)
    require(type(value) is Binary and form in FORMATS, "explicit binary format")
    if form == "auto":
        require(value.subtype in (0, 4), "generic or standard UUID source")
        rules.add("convert.auto")
        form = "uuid" if value.subtype == 4 else "base64"
    if form == "uuid":
        rules.add("convert.uuid")
        require(value.subtype == 4 and len(value.data) == 16, "standard UUID")
        s = value.data.hex()
        return "-".join((s[:8], s[8:12], s[12:16], s[16:20], s[20:]))
    rules.add("convert.bytes")
    if value.subtype == 4:
        require(form == "base64" and len(value.data) == 16, "standard UUID bytes")
        rules.add("convert.uuid_base64")
    else:
        require(value.subtype == 0, "generic bytes")
    if form == "utf8":
        try:
            return value.data.decode("utf-8")
        except UnicodeDecodeError as exc:
            raise InvalidFormat("convert.utf8_error") from exc
    if form == "hex":
        rules.add("convert.hex_upper")
        return value.data.hex().upper()
    if form == "base64url":
        rules.add("convert.url_padding")
        return b64encode(value.data, altchars=b"-_").rstrip(b"=").decode("ascii")
    return b64encode(value.data).decode("ascii")


def check_subtype(subtype):
    from .expressions import ExpressionFailure
    if type(subtype) is str:
        raise ExpressionFailure("convert.subtype_number", 4341108)
    if type(subtype) is float and -1 < subtype < 256 and not subtype.is_integer():
        raise ExpressionFailure("convert.subtype_integer", 4341106)
    require(type(subtype) is int, "int32 binary subtype")
    if not 0 <= subtype <= 255:
        raise ExpressionFailure("convert.subtype_range", 4341107)
    if subtype in RESTRICTED:
        raise ExpressionFailure("convert.restricted", RESTRICTED[subtype])
    require(subtype in (0, 3, 4, 5, 255), "modeled binary subtype")


def decode(value, form, subtype, rules):
    from .expressions import ExpressionFailure
    check_subtype(subtype)
    if type(value) is Binary:
        pair = value.subtype, subtype
        if pair in ((4, 255), (255, 0)):
            require(form is None and len(value.data) == 16, "16-byte user subtype relabel")
            rules.add("convert.user_subtype")
        else:
            require(value.subtype in (0, 4) and subtype in (0, 4) and len(value.data) == 16
                    and (form is None or (subtype, form) in ((4, "uuid"), (0, "base64"))),
                    "16 bytes under the generic and standard UUID subtypes")
        rules.add("convert.binary_relabel")
        return Binary(value.data, subtype)
    if type(value) is int:
        raise InvalidFormat()
    require(type(value) is str and form in FORMATS and form != "auto", "text with format")
    if subtype in (3, 5):
        require(form == "base64", "16-byte fixed subtype conversion from base64")
        data = decode(value, form, 0, rules).data
        if len(data) != 16:
            raise ExpressionFailure("convert.fixed_size", 13016802)
        rules.add("convert.fixed_size")
        return Binary(data, subtype)
    require(subtype in (0, 4), "generic binary or UUID text target")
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
    require(value.isascii() and (not url or "=" not in value), "canonical ASCII base64 input")
    encoded = value
    if url:
        if len(value) % 4 == 1 or any(c in value for c in "+/"):
            raise InvalidFormat("convert.url_invalid")
        encoded += "=" * (-len(value) % 4)
    try:
        data = b64decode(encoded, altchars=b"-_" if url else None, validate=True)
    except ValueError as error:
        if url:
            raise InvalidFormat("convert.url_invalid") from error
        require(not url and any(c in value for c in "-_"), "isolated base64 alphabet error")
        raise InvalidFormat() from error
    binary = Binary(data)
    require(encode(binary, form, rules) == value, "canonical base64 text")
    return binary
