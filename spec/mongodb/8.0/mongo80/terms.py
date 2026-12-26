"""Typed observations, constrained variation and per-history opaque handles."""

from dataclasses import dataclass, fields, is_dataclass
from enum import Enum
from math import isfinite, isnan
from typing import Any

from .log_records import concern_entries, diagnostic_commands, valid_record


class Unsupported(ValueError):
    """A request outside the domain of a rule has no predicted result."""


def require(condition, detail):
    if not condition:
        raise Unsupported(detail)


class BsonLimit(Enum):
    """Payload-free BSON keys at the two ends of the sort order."""
    MIN_KEY = 0xff
    MAX_KEY = 0x7f


class Long(int):
    """A BSON int64, including when the value would fit in int32."""

    def __new__(cls, value):
        require(type(value) is int and -(2**63) <= value < 2**63, "invalid int64")
        return super().__new__(cls, value)


@dataclass(frozen=True)
class ObjectId:
    data: bytes


@dataclass(frozen=True)
class Undefined:
    """Deprecated payload-free type 6. Distinct from null and a missing field."""


@dataclass(frozen=True)
class DBPointer:
    namespace: str
    identifier: ObjectId

    def __post_init__(self):
        require(type(self.namespace) is str and "\0" not in self.namespace, "DBPointer namespace")
        require(type(self.identifier) is ObjectId and len(self.identifier.data) == 12, "DBPointer ObjectId")


@dataclass(frozen=True)
class Symbol:
    text: str

    def __post_init__(self):
        require(type(self.text) is str, "BSON symbol string")


@dataclass(frozen=True)
class Binary:
    data: bytes
    subtype: int = 0


@dataclass(frozen=True)
class Decimal128:
    """Preserve the full BID payload, including signed zeros and NaN payloads."""
    bits: int

    def __post_init__(self):
        require(type(self.bits) is int and 0 <= self.bits < 2**128, "128-bit decimal payload")


@dataclass(frozen=True)
class DecimalResult:
    """A Decimal128 result whose value is specified independently of its quantum."""
    expected: Decimal128

    def __post_init__(self):
        require(type(self.expected) is Decimal128, "decimal result value")


@dataclass(frozen=True)
class BulkOversize:
    """Only the two pre-dispatch inputs of CRUD prose case 12."""
    field: str
    size: int = 48_000_000

    def __post_init__(self):
        require(type(self.field) is str and self.field in ("namespace", "document")
                and type(self.size) is int and self.size == 48_000_000, "fixed client bulk limit case")


@dataclass(frozen=True)
class RepeatedText:
    """Exact large ASCII string, expanded only for BSON transport."""
    char: str
    size: int

    def __post_init__(self):
        require(type(self.char) is str and len(self.char) == 1 and self.char.isascii()
                and type(self.size) is int and 0 < self.size <= 16 * 1024 * 1024, "bounded repeated text")


@dataclass(frozen=True)
class CorpusDocument:
    """A nested BSON document compared by bytes in the storage corpus."""
    data: bytes

    def __post_init__(self):
        require(type(self.data) is bytes and len(self.data) >= 5 and self.data[-1] == 0
                and int.from_bytes(self.data[:4], "little") == len(self.data), "corpus document boundary")


@dataclass(frozen=True)
class Code:
    """A BSON Code scalar, or Code With Scope when a document is supplied."""
    text: str
    scope: dict | None = None

    def __post_init__(self):
        require(type(self.text) is str and "\0" not in self.text, "libbson JavaScript string")
        require(self.scope is None or type(self.scope) is dict, "document scope")


@dataclass(frozen=True)
class Regex:
    pattern: str
    options: str = ""

    def __post_init__(self):
        require(type(self.pattern) is str and "\0" not in self.pattern, "regex pattern cstring")
        require(type(self.options) is str and self.options == "".join(c for c in "ilmsux" if c in self.options),
                "canonical BSON regex flags")


@dataclass(frozen=True)
class FreshPassword:
    """Runtime-only input for a disposable account. No value is stored here."""


@dataclass(frozen=True)
class Millis:
    value: int


@dataclass(frozen=True)
class Timestamp:
    """BSON logical time, with seconds above the unsigned increment."""
    value: int

    def __post_init__(self):
        require(type(self.value) is int and 0 <= self.value < 2**64, "invalid BSON timestamp")


@dataclass(frozen=True)
class Ref:
    name: str
    kind: "Kind | None" = None


class Kind(Enum):
    NONEMPTY = "nonempty string"
    STRING = "string"
    BOOLEAN = "boolean"
    ADDRESS_BITS = "32- or 64-bit processor"
    LOOPBACK_CLIENT = "IPv4 loopback client with a decimal TCP port"
    LOCK_MODE = "lock mode"
    CONVERSION = "lock conversion mode or NONE"
    INTEGER = "integer"
    INT32 = "int32"
    DOUBLE = "BSON double"
    DECIMAL128 = "BSON Decimal128"
    POSITIVE = "positive integer"
    NONNEGATIVE = "nonnegative integer"
    NONNEGATIVE_INT32 = "nonnegative int32"
    FAILED_STATUS = "nonempty error status distinct from OK"
    NONNEGATIVE_NUMBER = "finite nonnegative number"
    FINITE_NUMBER = "finite number"
    COUNTER = "nonnegative int64"
    TXN_NUMBER = "positive int64"
    LOGICAL_TIME = "positive BSON timestamp"
    BINARY = "generic binary"
    ENCRYPTED = "nonempty BSON encrypted value"
    INT64 = "int64"
    POSITIVE_INT64 = "positive int64"
    WALL_TIME = "BSON datetime"
    TOKEN = "nonempty resume token document"
    LIVE_CURSOR = "nonzero int64"
    RENAME_TEMP = "temporary collection name used by cross-database rename"
    OBJECT_ID = "ObjectId"
    UUID = "16-byte BSON UUID"
    UUID4 = "BSON UUID version 4"
    DOCUMENT = "document"
    CHECKSUM = "32 hexadecimal digits"
    HEX = "nonempty hexadecimal string"
    UNIT_DOUBLE = "double bounded by zero and one"
    CORRELATION = "double between minus one and one inclusive"

    def accepts(self, value):
        if self is Kind.STRING:
            return type(value) is str
        if self is Kind.BOOLEAN:
            return type(value) is bool
        if self is Kind.ADDRESS_BITS:
            return type(value) in (int, Long, float) and value in (32, 64)
        if self is Kind.LOOPBACK_CLIENT:
            if type(value) is not str:
                return False
            host, _, port = value.partition(":")
            return (host == "127.0.0.1" and 1 <= len(port) <= 5 and port.isascii() and port.isdigit()
                    and not port.startswith("0") and int(port) <= 65535)
        if self is Kind.LOCK_MODE:
            return type(value) is str and value in ("S", "X", "IS", "IX")
        if self is Kind.CONVERSION:
            return Kind.LOCK_MODE.accepts(value) or value == "NONE"
        if self is Kind.NONNEGATIVE_NUMBER:
            return type(value) in (int, Long, float) and 0 <= value < float("inf")
        if self is Kind.FINITE_NUMBER:
            return type(value) in (int, Long, float) and isfinite(value)
        if self is Kind.WALL_TIME:
            return type(value) is Millis and type(value.value) is int and -(2**63) <= value.value < 2**63
        if self is Kind.TOKEN:
            return type(value) is dict and bool(value)
        if self is Kind.RENAME_TEMP:
            return (type(value) is str and value.startswith("tmp") and value[8:] == ".renameCollection"
                    and value[3:8].isascii() and value[3:8].isalnum())
        if self is Kind.LOGICAL_TIME:
            return type(value) is Timestamp and value.value > 0
        if self is Kind.BINARY:
            return type(value) is Binary and value.subtype == 0 and type(value.data) is bytes
        if self is Kind.ENCRYPTED:
            return (type(value) is Binary and type(value.subtype) is int and value.subtype == 6
                    and type(value.data) is bytes and len(value.data) > 0)
        if self is Kind.INT64:
            return type(value) is Long
        if self is Kind.POSITIVE_INT64:
            return type(value) is Long and value > 0
        if self is Kind.UNIT_DOUBLE:
            return type(value) is float and 0.0 <= value <= 1.0
        if self is Kind.CORRELATION:
            return type(value) is float and -1.0 <= value <= 1.0
        if self is Kind.NONEMPTY:
            return type(value) is str and len(value) > 0
        if self is Kind.NONNEGATIVE_INT32:
            return type(value) is int and 0 <= value < 2 ** 31
        if self is Kind.INT32:
            return type(value) is int and -(2 ** 31) <= value < 2 ** 31
        if self is Kind.DOUBLE:
            return type(value) is float
        if self is Kind.DECIMAL128:
            return type(value) is Decimal128
        if self is Kind.FAILED_STATUS:
            return type(value) is str and bool(value) and value != "OK"
        if self is Kind.OBJECT_ID:
            return type(value) is ObjectId and len(value.data) == 12
        if self is Kind.UUID:
            return type(value) is Binary and value.subtype == 4 and len(value.data) == 16
        if self is Kind.UUID4:
            return (Kind.UUID.accepts(value) and (value.data[6] & 0xf0) == 0x40
                    and (value.data[8] & 0xc0) == 0x80)
        if self is Kind.DOCUMENT:
            return type(value) is dict
        if self is Kind.HEX:
            return type(value) is str and bool(value) and all(c in "0123456789abcdefABCDEF" for c in value)
        if self is Kind.CHECKSUM:
            return Kind.HEX.accepts(value) and len(value) == 32
        if self is Kind.LIVE_CURSOR:
            return type(value) is Long and value != 0
        if self is Kind.COUNTER:
            return type(value) is Long and value >= 0
        if self is Kind.TXN_NUMBER:
            return type(value) is Long and value > 0
        if type(value) not in (int, Long):
            return False
        return (self is Kind.INTEGER or (self is Kind.POSITIVE and value > 0)
                or (self is Kind.NONNEGATIVE and value >= 0))


@dataclass(frozen=True)
class NamespaceIn:
    database: str
    collections: tuple[str, ...] = ()

    def accepts(self, value):
        return (type(value) is str and "\x00" not in value and value.startswith(self.database + ".")
                and len(value) > len(self.database) + 1
                and (not self.collections or value[len(self.database) + 1:] in self.collections))


@dataclass(frozen=True)
class ConfigReplyVersion:
    """config.version serializes to int32 throughout its allowed range."""
    expected: Any = Kind.POSITIVE


@dataclass(frozen=True)
class ConfigVersion:
    """A positive int32 revision derived from the selected replica member."""
    initial: Ref
    offset: int = 0


@dataclass(frozen=True)
class CollectionOf:
    namespace: Ref
    database: str


@dataclass(frozen=True)
class DateInterval:
    """Strict BSON millisecond bounds for a clock-dependent profile."""
    low: int
    high: int

    def __post_init__(self):
        require(type(self.low) is int and type(self.high) is int and self.low < self.high, "open date interval")


@dataclass(frozen=True)
class ServerDuration:
    """A nonnegative BSON number of milliseconds reported by the server."""
    minimum: int

    def __post_init__(self):
        require(type(self.minimum) is int and self.minimum > 0, "positive server duration")


@dataclass(frozen=True)
class DurationDifference:
    """Open interval around a difference of positive monotonic durations in microseconds."""
    baseline: Ref
    expected: int
    tolerance: int

    def __post_init__(self):
        require(type(self.baseline) is Ref and self.baseline.kind is Kind.POSITIVE_INT64
                and type(self.expected) is int and type(self.tolerance) is int
                and 0 < self.tolerance < self.expected, "positive duration difference and tolerance")


@dataclass(frozen=True)
class ElapsedMillis:
    """Lower bound on an elapsed interval reported by a monotonic clock."""
    minimum: int

    def __post_init__(self):
        require(type(self.minimum) is int and self.minimum > 0, "positive observation interval")


@dataclass(frozen=True)
class WallDelay:
    """Minimum elapsed time between two dates on the same member."""
    initial: Ref
    milliseconds: int

    def __post_init__(self):
        require(type(self.initial) is Ref and self.initial.kind is Kind.WALL_TIME
                and type(self.milliseconds) is int and self.milliseconds > 0, "positive wall time interval")


@dataclass(frozen=True)
class WithinDelay(WallDelay):
    """The sampled clock is still in the half-open retention interval."""


@dataclass(frozen=True)
class WallFloor:
    """A BSON date no earlier than each of the given dates."""
    bounds: tuple[Ref, ...]

    def __post_init__(self):
        require(self.bounds and all(type(ref) is Ref for ref in self.bounds), "earlier clock readings")


@dataclass(frozen=True)
class PendingSnapshot:
    """A read-only wait target one minute beyond a member's current snapshot."""
    base: Ref

    def __post_init__(self):
        require(type(self.base) is Ref and self.base.kind is Kind.LOGICAL_TIME, "typed snapshot time")


@dataclass(frozen=True)
class TimeFloor:
    """A logical time at or after the timestamp bound to an earlier step."""
    lower: Ref


@dataclass(frozen=True)
class LaterTime(TimeFloor):
    """A logical timestamp strictly later than an earlier observation."""


@dataclass(frozen=True)
class EarlierTime:
    """A logical timestamp strictly before an observed upper bound."""
    upper: Ref


@dataclass(frozen=True)
class SnapshotWindow:
    """A committed read includes the seed and excludes a later primary-only write."""
    seed: Ref
    uncommitted: Ref

    def __post_init__(self):
        require(all(type(t) is Ref and t.kind in (None, Kind.LOGICAL_TIME) for t in (self.seed, self.uncommitted))
                and self.seed.name != self.uncommitted.name, "two distinct time handles")


@dataclass(frozen=True)
class AppliedDelay:
    """Difference in whole seconds fields of two BSON replication timestamps."""
    earlier: Ref
    minimum: int

    def __post_init__(self):
        require(type(self.earlier) is Ref and self.earlier.kind is Kind.LOGICAL_TIME
                and type(self.minimum) is int and self.minimum > 0, "positive applied timestamp gap")


@dataclass(frozen=True)
class SyncWarning:
    """The 8.0 sync-source warning identifies a configured host and threshold."""
    target: Ref

    def __post_init__(self):
        require(type(self.target) is Ref and self.target.kind is Kind.STRING, "sync target address")


@dataclass(frozen=True)
class Metric:
    """A cumulative integer metric, optionally with an exact increment."""
    previous: Ref
    delta: int | None = None


@dataclass(frozen=True)
class Advanced:
    """A cumulative counter with a positive lower bound on new events."""
    previous: Ref
    minimum: int = 1

    def __post_init__(self):
        require(type(self.minimum) is int and self.minimum > 0, "positive event minimum")


@dataclass(frozen=True)
class WriteNumber:
    """Next eligible command on this session within a collection bulk."""
    session: Ref
    prior: tuple[tuple[Ref, Ref], ...]


@dataclass(frozen=True)
class LaterElection:
    """Compare election identifiers as twelve unsigned bytes in network order."""
    previous: Ref

    def __post_init__(self):
        require(type(self.previous) is Ref and self.previous.kind is Kind.OBJECT_ID, "election identifier")


@dataclass(frozen=True)
class DifferentFrom:
    """Same type as a particular handle, with a different value in that namespace."""
    previous: Ref

    def __post_init__(self):
        require(type(self.previous) is Ref and type(self.previous.kind) is Kind, "typed reference for inequality")


@dataclass(frozen=True)
class RecordMean:
    """Exact physical mean or an adjacent whole byte when the quotient is fractional."""
    size: int
    count: int

    def __post_init__(self):
        require(type(self.count) is int and self.count > 0 and type(self.size) is int
                and self.size >= self.count, "nonempty physical record set")

    def accepts(self, value):
        low, rest = divmod(self.size, self.count)
        return (Kind.NONNEGATIVE_NUMBER.accepts(value)
                and value in (self.size / self.count, low, low + int(bool(rest))))


@dataclass(frozen=True)
class DistributedBytes:
    """The release distribution stage multiplies the same shard's mean by its count."""
    mean: Ref
    count: int

    def __post_init__(self):
        require(type(self.mean) is Ref and type(self.count) is int and self.count >= 0,
                "observed mean and nonnegative record count")


@dataclass(frozen=True)
class DuplicateInserts:
    """One sequence inserting identical explicitly identified documents."""
    count: int

    def __post_init__(self):
        require(type(self.count) is int and 1 <= self.count <= 100_000, "bounded duplicate inserts")


@dataclass(frozen=True)
class DuplicateErrors:
    """The write error keys cover all models except the allowed successful one."""
    attempted: int
    successes: int

    def __post_init__(self):
        require(type(self.attempted) is int and 1 <= self.attempted <= 100_001
                and type(self.successes) is int and 0 <= self.successes <= 1
                and self.successes < self.attempted, "duplicate error index domain")


@dataclass(frozen=True)
class BulkGenerated:
    """One homogeneous insert sequence with client-generated keys."""
    count: int

    def __post_init__(self):
        require(type(self.count) is int and 1 <= self.count <= 100_000, "bounded generated inserts")


@dataclass(frozen=True)
class RecordBatch:
    """All ascending integer document keys paired with distinct physical int64 IDs."""
    count: int

    def __post_init__(self):
        require(type(self.count) is int and self.count > 0, "positive record batch")


@dataclass(frozen=True)
class RecordAt:
    """A field from an independently checked batch in ascending physical order."""
    source: Ref
    index: int
    key: str

    def __post_init__(self):
        require(type(self.source) is Ref and type(self.index) is int and self.index >= 0
                and self.key in ("_id", "$recordId"), "physical scan position")


@dataclass(frozen=True)
class Bind:
    name: str
    kind: ("Kind | TimeFloor | WallFloor | NamespaceIn | Metric | Advanced | WriteNumber | DifferentFrom "
           "| RecordMean | RecordBatch | OneOf | Bag | Contains | TextIncludes | Distance | dict")
    fresh: bool = False


@dataclass(frozen=True)
class Increment:
    """Exact increase of an earlier int64 counter within this history."""
    base: Ref
    amount: int


@dataclass(frozen=True)
class Number:
    """Numeric equality where the cited rule does not require a BSON width."""
    value: int | float
    integral: bool = False


@dataclass(frozen=True)
class NumericBound:
    """Unified test comparison on int32, int64 and double, excluding Decimal128."""
    operator: str
    value: int | float

    def __post_init__(self):
        require(self.operator in ("$$lte", "$$gte"), "unified numeric comparison operator")
        require(type(self.value) in (int, Long, float), "unified comparison requires a numeric BSON operand")
        require(type(self.value) is not int or -(2**31) <= self.value < 2**31, "use Long for int64")


@dataclass(frozen=True)
class HexObjectId:
    """Structured log string for the BSON ObjectId on this command."""
    reference: Ref


@dataclass(frozen=True)
class CommandErrorCode:
    """libmongoc command error mapping for an already checked failed reply."""
    reply: Ref


@dataclass(frozen=True)
class SameInteger:
    """Equal to a previously bound integer across BSON int32/int64 widths."""
    reference: Ref


@dataclass(frozen=True)
class Distance:
    """A finite nonnegative measurement in the declared unit interval."""
    low: float
    high: float

    def __post_init__(self):
        require(0 <= self.low <= self.high and isfinite(self.high), "finite distance interval")


@dataclass(frozen=True)
class AsciiLog:
    """Truncated or complete ASCII log document with a fixed byte budget."""
    limit: int
    truncated: bool
    prefix: str = ""

    def __post_init__(self):
        require(type(self.limit) is int and self.limit >= 0 and type(self.prefix) is str
                and type(self.truncated) is bool and len(self.prefix) <= self.limit and self.prefix.isascii(), "log byte limit")


@dataclass(frozen=True)
class LogPrefix:
    """Longest UTF-8 prefix of an earlier fully checked rendering, plus ellipsis on truncation."""
    full: Ref
    limit: int

    def __post_init__(self):
        require(type(self.full) is Ref and type(self.limit) is int and self.limit >= 0, "log prefix")


@dataclass(frozen=True)
class TextIncludes:
    """Require named values without prescribing the rest of the message."""
    fragments: tuple[str, ...]


@dataclass(frozen=True)
class ShardErrorMessages:
    """One stringified error per shard in the driver's combined concern form."""
    shards: tuple[str, ...]
    code: int
    name: str

    def __post_init__(self):
        require(type(self.shards) is tuple and len(self.shards) > 1
                and all(type(s) is str and s for s in self.shards)
                and len(set(self.shards)) == len(self.shards) and type(self.code) is int and self.code > 0,
                "distinct error sources")
        require(type(self.name) is str and self.name.isidentifier(), "error name")

    def identifies(self, detail):
        # The driver examples abbreviate the stringified errors. Resolve
        # a symbolic status or explicit fields, never a number in prose.
        detail = detail.strip()
        prefix = "multiple errors reported"
        if detail.casefold().startswith(prefix):
            detail = detail[len(prefix):].lstrip(" :")
        if not detail.startswith("{"):
            return detail.startswith(self.name + ":")
        if not detail.endswith("}"):
            return False
        found = set()
        for item in detail[1:-1].split(","):
            key, _, value = item.partition(":")
            key = key.strip().strip('"')
            if key in ("code", "codeName"):
                if key in found:
                    return False
                if key == "code" and value.strip() != str(self.code):
                    return False
                if key == "codeName" and value.strip().strip('"') != self.name:
                    return False
                found.add(key)
        return bool(found)

    def accepts(self, value):
        if type(value) is not str:
            return False
        unused = set(self.shards)
        for entry in value.split(" :: and :: "):
            detail, _, shard = entry.strip().rpartition(" at ")
            if shard not in unused or not self.identifies(detail):
                return False
            unused.remove(shard)
        return not unused


@dataclass(frozen=True)
class Diagnostic:
    """Deny the registered ASCII spellings in every case variant."""
    excluded: tuple[str, ...]

    def __post_init__(self):
        require(type(self.excluded) is tuple and self.excluded
                and all(type(s) is str and s and s.isascii() for s in self.excluded), "diagnostic exclusions")


@dataclass(frozen=True)
class OmitSpelling:
    """Exclude an input spelling without excluding its canonical case variant."""
    text: str

    def __post_init__(self):
        require(type(self.text) is str and self.text, "diagnostic spelling")


@dataclass(frozen=True)
class MessageWording:
    """A diagnostic must contain the selected phrase and omit the other."""
    required: str
    excluded: str

    def __post_init__(self):
        require(all(type(s) is str and s for s in (self.required, self.excluded))
                and self.excluded not in self.required, "distinct diagnostic phrases")


@dataclass(frozen=True)
class IfPresent:
    """A document member or one array item may be absent. If supplied it must match."""
    pattern: Any


@dataclass(frozen=True)
class Contains:
    """An open document with required fields and explicit forbidden fields."""
    fields: dict
    absent: tuple = ()
    payload_beyond: tuple = ()
    conflict_groups: tuple = ()


@dataclass(frozen=True)
class RecoveryResult:
    """Choose by a prior delivered token. Keep callback bindings local to this call."""
    token: Ref
    nonempty: Contains
    empty: Contains

    @property
    def fields(self):
        # Command/event validation sees the identical outgoing request on either path.
        return self.nonempty.fields


@dataclass(frozen=True)
class NamedEntry:
    """A mapping between a shard name and a private deployment address."""
    key: str | Ref
    value: str | Ref


@dataclass(frozen=True)
class AddressMap:
    """A relation with exact domain. Every occurrence must have the specified value."""
    entries: tuple[NamedEntry, ...]


@dataclass(frozen=True)
class MapFields:
    """Lossless observed BSON pairs in the three getShardMap result fields."""
    pairs: tuple[tuple[str, str], ...]


@dataclass(frozen=True)
class UniqueKeys:
    """No repeated keys in the original BSON representation."""


@dataclass(frozen=True)
class OnlyValue:
    """Check the sole entry of a map whose key is validated independently."""
    pattern: Contains


@dataclass(frozen=True)
class ReplicaShardResult:
    """One shard result with the complete member list, in any host order."""
    members: tuple[Ref, ...]
    result: Contains

    def __post_init__(self):
        require(len(self.members) > 1 and len(set(self.members)) == len(self.members)
                and all(type(r) is Ref and r.kind is Kind.STRING for r in self.members),
                "distinct replica addresses")


@dataclass(frozen=True)
class ShardResult:
    """One shard response indexed by a nonempty shard label and the private member."""
    member: Ref
    result: Contains


@dataclass(frozen=True)
class ShardResults:
    """Results for data-bearing owners. A member that did no work may be omitted."""
    required: tuple[ShardResult, ...]
    optional: tuple[ShardResult, ...] = ()
    excluded: tuple[Ref, ...] = ()


@dataclass(frozen=True)
class OrderedDocument:
    """Every field and its position in a compound key are significant."""
    fields: dict


@dataclass(frozen=True)
class LastField:
    """An exact document with one field ordered after all its siblings."""
    fields: dict
    last: str


@dataclass(frozen=True)
class OneOf:
    """Exactly one of the complete alternatives must match."""
    choices: tuple[Contains | dict | Ref | str, ...]
    agreement: str | None = None


@dataclass(frozen=True)
class DatabaseListing:
    """A complete, unordered enumeration with one privately controlled name."""
    name: str
    present: bool
    names_only: bool

    def __post_init__(self):
        require(Kind.NONEMPTY.accepts(self.name) and type(self.present) is bool and type(self.names_only) is bool,
                "one known database and listing format")


@dataclass(frozen=True)
class Elements:
    """Variable-length array. Elements cannot introduce handles."""
    member: Any
    minimum: int = 0
    first: Any = None
    some: Any = None


@dataclass(frozen=True)
class VersionString:
    patch: Ref


@dataclass(frozen=True)
class DiskMiB:
    """A nonnegative int64 size in whole mebibytes, derived from the byte total."""
    octets: Ref


@dataclass(frozen=True)
class Capacity:
    """Filesystem capacity must cover the used space on this device and scale."""
    used: Ref


@dataclass(frozen=True)
class Total:
    parts: tuple[Ref, ...]


@dataclass(frozen=True)
class CommandList:
    """The manual specifies membership without fixing a result field name."""
    required: tuple[str, ...]


@dataclass(frozen=True)
class SortedCommands:
    """The release lists commands as ordered names with descriptor documents."""
    members: Contains


@dataclass(frozen=True)
class ConcernLog:
    """A single tagged operation with a server-selected concern in its log attributes."""
    command: str
    comment: str
    effective: dict


@dataclass(frozen=True)
class LogEntries:
    total: Ref


@dataclass(frozen=True)
class RotationEntries:
    total: Ref
    commands: tuple[dict, ...]


@dataclass(frozen=True)
class Labels:
    """An open set of string labels with mandatory and forbidden members."""
    required: tuple[str, ...]
    forbidden: tuple[str, ...] = ()


@dataclass(frozen=True)
class GrantedActions:
    """Effective cluster actions in a built-in role, independent of grouping."""
    required: tuple[str, ...]

    def accepts(self, value):
        if type(value) is not list or not self.required:
            return False
        available = set()
        for item in value:
            if type(item) is not dict or type(item.get("resource")) is not dict or not item["resource"]:
                return False
            names = item.get("actions")
            if type(names) is not list or not names or any(type(name) is not str or not name for name in names):
                return False
            resource = item["resource"]
            if len(resource) == 1 and (resource.get("cluster") is True or resource.get("anyResource") is True):
                available.update(names)
        return set(self.required) <= available


@dataclass(frozen=True)
class LocalActions:
    """Effective privileges on a finite set of resources and actions, including absent grants."""
    database: str
    domain: tuple[tuple[str, str], ...]
    granted: tuple[tuple[str, str], ...]

    def accepts(self, value):
        if type(value) is not list or not self.domain:
            return False
        actual = set()
        for item in value:
            if type(item) is not dict or set(item) != {"resource", "actions"}:
                return False
            target, actions = item["resource"], item["actions"]
            if (type(target) is not dict or set(target) != {"db", "collection"}
                    or target["db"] != self.database or type(target["collection"]) is not str
                    or type(actions) is not list or not actions
                    or any(type(a) is not str or not a for a in actions)):
                return False
            name = target["collection"]
            for coll, action in self.domain:
                if action in actions and (name == coll or name == "" and not coll.startswith("system.")):
                    actual.add((coll, action))
        return actual == set(self.granted)


@dataclass(frozen=True)
class Privileges:
    """Exact resource/action relation, independent of array order and grouping."""
    database: str
    grants: tuple

    def accepts(self, value):
        if type(value) is not list:
            return False
        actual = set()
        for doc in value:
            if type(doc) is not dict or set(doc) != {"resource", "actions"}:
                return False
            target, actions = doc["resource"], doc["actions"]
            if (type(target) is not dict or set(target) != {"db", "collection"}
                    or target["db"] != self.database or type(target["collection"]) is not str
                    or type(actions) is not list or not actions or any(type(a) is not str for a in actions)):
                return False
            actual.update((target["collection"], action) for action in actions)
        return actual == set(self.grants)


@dataclass(frozen=True)
class SessionRows:
    """One row per local UUID, including the named cursors of the selected owners."""
    cursors: tuple[tuple[Ref, Bind | Ref], ...]
    all_users: bool = False

    def __post_init__(self):
        require(type(self.all_users) is bool and self.cursors and
                len({session.name for session, _ in self.cursors}) == len(self.cursors) and
                all(type(session) is Ref and type(owner) in (Bind, Ref) and owner.kind is Kind.BINARY
                    for session, owner in self.cursors), "distinct session handles and binary owners")


@dataclass(frozen=True)
class GeneratedIds:
    """A 24-bit counter cycle or two branches of a fork in a fresh C program."""
    mode: str

    def __post_init__(self):
        require(self.mode in ("cycle", "fork", "cached"), "known ObjectId observation")

    def verify(self, sample, path):
        cycle = self.mode == "cycle"
        fields = ("first", "preWrap", "postWrap", "last") if cycle else ("before", "child", "childNext", "parent")
        expected = {"start", "end", *fields}
        if cycle:
            expected.update(("advances", "processChanges", "wraps", "wrapAt"))
        if type(sample) is not dict or set(sample) != expected:
            raise Violation(f"{path} incomplete ObjectId sample")
        start, end = sample["start"], sample["end"]
        if type(start) is not Long or type(end) is not Long or not 0 <= start <= end < 2**32:
            raise Violation(f"{path} invalid bounds on generation time")
        counters, tokens = [], []
        for key in fields:
            oid = sample[key]
            if type(oid) is not ObjectId or type(oid.data) is not bytes or len(oid.data) != 12:
                raise Violation(f"{path}.{key} expected an ObjectId")
            if not start <= int.from_bytes(oid.data[:4], "big") <= end:
                raise Violation(f"{path}.{key} time outside generation window")
            tokens.append(oid.data[4:9])
            counters.append(int.from_bytes(oid.data[9:], "big"))
        first = counters[0]
        modulus = 1 << 24
        if cycle:
            totals = {k: sample[k] for k in ("advances", "processChanges", "wraps", "wrapAt")}
            if not same_pattern(totals, {"advances": modulus, "processChanges": 0,
                                         "wraps": 1, "wrapAt": modulus - first}):
                raise Violation(f"{path} expected one complete counter cycle")
            if counters != [first, modulus - 1, 0, first] or len(set(tokens)) != 1:
                raise Violation(f"{path} inconsistent rollover samples")
        else:
            if counters != [first, (first + 1) % modulus, (first + 2) % modulus, (first + 1) % modulus]:
                raise Violation(f"{path} inconsistent counters across fork")
            if (tokens[0] != tokens[3] or tokens[1] != tokens[2]
                    or (tokens[0] == tokens[1]) != (self.mode == "cached")):
                raise Violation(f"{path} unexpected process bytes across fork")


@dataclass(frozen=True)
class PreferredPartition:
    """Positive nominal cuts in thousandths with an exact ordered identifier list per interval."""
    cuts: tuple[int, ...]
    groups: tuple[tuple[int, ...], ...]

    def __post_init__(self):
        require(type(self.cuts) is tuple and all(type(n) is int and 0 < n <= 10000 for n in self.cuts)
                and self.cuts == tuple(sorted(set(self.cuts))), "increasing positive nominal cuts")
        require(type(self.groups) is tuple and len(self.cuts) == len(self.groups) + 1 > 2
                and all(type(g) is tuple and g and all(type(i) is int for i in g) for g in self.groups),
                "one nonempty member list per interval")
        ids = [i for group in self.groups for i in group]
        require(sorted(ids) == list(range(len(ids))), "each ordinal occurs exactly once")

    @staticmethod
    def close(value, nominal):
        # Integer comparisons are exact. For finite doubles the release
        # tests use an absolute delta of 0.0001. Compare as ratios to keep
        # rounding in the check itself from shifting the endpoints.
        if type(value) in (int, Long):
            return value * 1000 == nominal
        if type(value) is not float or not isfinite(value):
            return False
        n, d = value.as_integer_ratio()
        return abs(n * 1000 - d * nominal) * 10 < d

    def verify(self, values, path):
        if type(values) is not list or len(values) != len(self.groups):
            raise Violation(f"{path} incorrect number of preferred intervals")
        pending = dict(enumerate(self.groups))
        limits = {}
        for i, row in enumerate(values):
            if (type(row) is not dict or set(row) != {"_id", "members", "count"}
                    or type(row["_id"]) is not dict or set(row["_id"]) != {"min", "max"}):
                raise Violation(f"{path}[{i}] expected a preferred interval with count and members")
            low, high = row["_id"]["min"], row["_id"]["max"]
            position = next((j for j in pending if self.close(low, self.cuts[j])), None)
            if position is None or not self.close(high, self.cuts[position + 1]):
                raise Violation(f"{path}[{i}] incorrect or repeated preferred interval")
            members = pending.pop(position)
            if (type(row["count"]) is not int or row["count"] != len(members)
                    or not same_pattern(row["members"], list(members))):
                raise Violation(f"{path}[{i}] wrong cardinality or member order")
            for k, value in ((position, low), (position + 1, high)):
                if not same_pattern(limits.setdefault(k, value), value):
                    raise Violation(f"{path}[{i}] nonidentical shared boundary")


@dataclass(frozen=True)
class Bag:
    """Unordered array with multiplicity. Members must be ground patterns."""
    members: list


@dataclass(frozen=True)
class IndexFindings:
    """One error per affected namespace, with an optional response-size cut."""
    namespaces: tuple[str, ...]
    error: Contains
    index: RepeatedText
    truncated: bool

    def __post_init__(self):
        require(type(self.namespaces) is tuple and self.namespaces
                and all(type(n) is str and n for n in self.namespaces)
                and len(set(self.namespaces)) == len(self.namespaces), "unique index namespaces")
        require(type(self.error) is Contains and type(self.index) is RepeatedText
                and type(self.truncated) is bool and len(self.namespaces) > int(self.truncated),
                "bounded index findings")


@dataclass(frozen=True)
class KeyUpdates:
    """Update statements in any order with one known UUID selector per key."""
    statements: list

    def __post_init__(self):
        selectors = [s.fields["q"] for s in self.statements]
        def uuid(value):
            return Kind.UUID.accepts(value) or type(value) is Ref and value.kind is Kind.UUID

        require(selectors and all(set(q) == {"_id"} and uuid(q["_id"]) for q in selectors)
                and len({q["_id"] for q in selectors}) == len(selectors), "distinct key selectors")


@dataclass(frozen=True)
class IndexSpecs:
    """Ready index specs must also equal a previously checked plain listing."""
    expected: Bag
    previous: Ref


@dataclass(frozen=True)
class LocalSample:
    """One shard's winning plan, including the local sample document source."""
    namespace: str
    random_cursor: bool
    size: int

    def __post_init__(self):
        require(type(self.namespace) is str and "." in self.namespace and type(self.random_cursor) is bool,
                "sampling plan on a shard namespace")
        require(type(self.size) is int and 0 < self.size <= 200, "local draw on 200 rows")


@dataclass(frozen=True)
class ViewScan:
    """A sampling pipeline on a view with a single collection source."""
    namespace: str

    def __post_init__(self):
        require(type(self.namespace) is str and "." in self.namespace, "view source namespace")


@dataclass(frozen=True)
class SampleExecution:
    """One sampling document source in the unsharded winning pipeline."""
    namespace: str
    random_cursor: bool

    def __post_init__(self):
        require(type(self.namespace) is str and "." in self.namespace and type(self.random_cursor) is bool,
                "sampling plan on a single namespace")


@dataclass(frozen=True)
class WindowExecution:
    """Follow executed stages only. Rejected plans and user documents are not evidence."""
    returned: int


@dataclass(frozen=True)
class CarryRows:
    """A single forward fill whose input order is not prescribed."""
    members: list
    field: str

    def __post_init__(self):
        require(type(self.members) is list and all(type(r) is dict and type(r.get("_id")) is int
                                                   for r in self.members) and
                len({r["_id"] for r in self.members}) == len(self.members), "distinct int32 input IDs")
        require(type(self.field) is str and self.field and self.field != "_id", "one carry-forward field")


@dataclass(frozen=True)
class Scores:
    """Every matching row, ordered by a projected relevance score."""
    members: list
    field: str


@dataclass(frozen=True)
class FrequentValues:
    """Top integer keys with a fixed limit and no assumed tie breaker."""
    field: str
    counts: dict
    limit: int

    def __post_init__(self):
        require(self.field and self.counts and type(self.limit) is int and self.limit > 0
                and all(type(k) is int and type(v) is int and v > 0 for k, v in self.counts.items()),
                "nonempty integer frequencies")


@dataclass(frozen=True)
class LongFrequencies(FrequentValues):
    """The BSON command preserves int64 frequencies and the original int32 key."""


@dataclass(frozen=True)
class Sample:
    """Unordered subset of documents with unique int32 IDs, optionally of fixed size."""
    population: list
    count: int | None

    def __post_init__(self):
        rows = self.population
        require(type(rows) is list and len(rows) <= 1000 and
                all(type(row) is dict and type(row.get("_id")) is int and -(2**31) <= row["_id"] < 2**31
                    for row in rows)
                and len({row["_id"] for row in rows}) == len(rows), "distinct small-population IDs")
        require(self.count is None or type(self.count) is int and 0 <= self.count <= len(rows),
                "sample size within population")


@dataclass(frozen=True)
class SampleTrial:
    """One of one hundred small draws, then a separate full draw."""
    ordinal: int
    POPULATION = 1000
    DRAWS = 100
    SIZE = 10
    MINIMUM = 250

    def __post_init__(self):
        require(type(self.ordinal) is int and 1 <= self.ordinal <= self.DRAWS + 1, "sample trial number")

    @staticmethod
    def member(i):
        return {"_id": i, "paddingStr": "abcdefghijklmnopqrstuvwxyz"}

    @property
    def final(self):
        return self.ordinal == self.DRAWS + 1

    @property
    def count(self):
        return self.POPULATION if self.final else self.SIZE


@dataclass(frozen=True)
class SamplePage:
    """A cursor interval of one fixed-size draw, in arbitrary sample order."""
    label: str
    members: Sample
    offset: int
    size: int

    def __post_init__(self):
        require(type(self.label) is str and self.label and type(self.members) is Sample
                and self.members.count is not None and self.members.count > 0, "fixed-size named draw")
        require(type(self.offset) is int and type(self.size) is int and self.offset >= 0
                and (self.size > 0 or self.size == self.offset == 0)
                and self.offset + self.size <= self.members.count, "valid draw interval")


@dataclass(frozen=True)
class NamedParameters:
    """A unique row per requested name, with explicit wildcard exclusions."""
    selected: dict
    wildcard: bool = False
    excluded: tuple = ()

    def __post_init__(self):
        require(type(self.selected) is dict and self.selected and type(self.wildcard) is bool
                and all(type(key) is str and key and key != "*" and type(value) is Contains
                        and "_id" not in value.fields for key, value in self.selected.items()),
                "nonempty parameter projection by name")
        require(type(self.excluded) is tuple and (self.wildcard or not self.excluded)
                and all(type(k) is str and k and k not in self.selected for k in self.excluded)
                and len(set(self.excluded)) == len(self.excluded), "distinct wildcard exclusions")


@dataclass(frozen=True)
class CatalogPage:
    """A slice of an unspecified permutation of uniquely named entries."""
    label: str
    members: tuple
    offset: int
    size: int

    def __post_init__(self):
        require(type(self.label) is str and self.label and type(self.members) is tuple,
                "named catalog enumeration")
        require(type(self.offset) is int and type(self.size) is int and self.offset >= 0
                and self.size > 0 and self.offset + self.size <= len(self.members), "valid page interval")
        require(all(type(m) is Contains and type(m.fields.get("name")) is str for m in self.members)
                and len({m.fields["name"] for m in self.members}) == len(self.members),
                "unique catalog names")


class Violation(AssertionError):
    pass


def resolve(value, bindings):
    if type(value) is RecordAt:
        rows = resolve(value.source, bindings)
        if type(rows) is not list or value.index >= len(rows):
            raise Violation("unavailable physical scan position")
        _match(RecordBatch(len(rows)), rows, bindings, "records")
        return sorted(rows, key=lambda row: row["$recordId"])[value.index][value.key]
    if type(value) is PendingSnapshot:
        target = resolve(value.base, bindings).value + (60 << 32)
        if target >= 2**64:
            raise Violation("pending snapshot would wrap the BSON timestamp")
        return Timestamp(target)
    if type(value) is ConfigVersion:
        base = resolve(value.initial, bindings)
        if (not Kind.POSITIVE.accepts(base) or type(value.offset) is not int
                or value.offset < 0 or base + value.offset >= 2**31):
            raise Violation("invalid replica configuration revision")
        return int(base) + value.offset
    if type(value) is CollectionOf:
        ns = resolve(value.namespace, bindings)
        if not NamespaceIn(value.database).accepts(ns):
            raise Violation("invalid cursor namespace")
        return ns[len(value.database) + 1:]
    if type(value) is Ref:
        if value.name not in bindings:
            raise Violation(f"unbound handle {value.name}")
        if value.kind is not None and not value.kind.accepts(bindings[value.name]):
            raise Violation(f"invalid type for handle {value.name}")
        return bindings[value.name]
    if type(value) is dict:
        return {key: resolve(v, bindings) for key, v in value.items()}
    if type(value) is list:
        return [resolve(v, bindings) for v in value]
    return value


def _match(pattern, value, env, path):
    if type(pattern) is RecoveryResult:
        token = resolve(pattern.token, env)
        if type(token) is not dict:
            raise Violation(f"{path} missing recovery document")
        return _match(pattern.nonempty if token else pattern.empty, value, dict(env), path)
    if type(pattern) is LocalSample:
        # A merge bound can also appear on each shard. Only a single
        # trailing limit with the exact requested bound is admissible.
        stages = value
        if type(value) is list and value and type(value[-1]) is dict and "$limit" in value[-1]:
            if [k for k in value[-1] if k.startswith("$")] != ["$limit"] or next(iter(value[-1])) != "$limit":
                raise Violation(f"{path} ambiguous shard limit")
            _match(Number(pattern.size, True), value[-1]["$limit"], env, path + "[-1].$limit")
            stages = value[:-1]
        _match(SampleExecution(pattern.namespace, pattern.random_cursor), stages, env, path)
        if any("$limit" in s for s in stages):
            raise Violation(f"{path} misplaced shard limit")
        name = "$sampleFromRandomCursor" if pattern.random_cursor else "$sample"
        draw, = [s[name] for s in stages if name in s]
        _match(Contains({"size": Number(pattern.size, True)}), draw, env, path + "." + name)
        winner = value[0]["$cursor"]["queryPlanner"]["winningPlan"]
        pending = [winner.get("queryPlan", winner)]
        names = set()
        while pending:
            node = pending.pop()
            if (type(node) is not dict or type(node.get("stage")) is not str or not node["stage"]
                    or "inputStage" in node and "inputStages" in node):
                raise Violation(f"{path} ambiguous shard winning plan")
            names.add(node["stage"])
            if "inputStage" in node:
                pending.append(node["inputStage"])
            if "inputStages" in node:
                if type(node["inputStages"]) is not list or not node["inputStages"]:
                    raise Violation(f"{path} missing shard input stages")
                pending.extend(node["inputStages"])
        random = {"QUEUED_DATA", "MULTI_ITERATOR"}
        if pattern.random_cursor:
            if not random <= names or "COLLSCAN" in names:
                raise Violation(f"{path} expected local queued data and multi-iterator")
        elif "COLLSCAN" not in names or random & names:
            raise Violation(f"{path} expected a local scan")
        return
    if type(pattern) is ViewScan:
        _match(SampleExecution(pattern.namespace, False), value, env, path)
        plan = value[0]["$cursor"]["queryPlanner"]["winningPlan"]
        node = plan.get("queryPlan", plan)
        while type(node) is dict and type(node.get("stage")) is str and "inputStage" in node:
            if not node["stage"] or "inputStages" in node or node["stage"] == "COLLSCAN":
                raise Violation(f"{path} ambiguous winning plan for the view source")
            node = node["inputStage"]
        if type(node) is not dict or node.get("stage") != "COLLSCAN" or "inputStages" in node:
            raise Violation(f"{path} expected a winning collection scan on the view source")
        return
    if type(pattern) is SampleExecution:
        if (type(value) is not list or len(value) < 2 or not all(type(s) is dict and s for s in value)
                or next(iter(value[0])) != "$cursor"):
            raise Violation(f"{path} missing unsharded cursor stages")
        root = Contains({"stage": Kind.NONEMPTY})
        winning = OneOf((Contains(root.fields, ("queryPlan",)), Contains({"queryPlan": root})))
        planner = Contains({"namespace": pattern.namespace, "winningPlan": winning})
        _match(Contains({"$cursor": Contains({"queryPlanner": planner})}), value[0], env, path + "[0]")
        wanted = "$sampleFromRandomCursor" if pattern.random_cursor else "$sample"
        actual = [next(iter(stage)) for stage in value]
        for name, stage in zip(actual, value, strict=True):
            if ([k for k in stage if k.startswith("$")] != [name] or type(stage[name]) is not dict):
                raise Violation(f"{path} ambiguous pipeline stage")
        if (actual.count("$cursor") != 1 or
                [name for name in actual if name in ("$sampleFromRandomCursor", "$sample")] != [wanted]):
            raise Violation(f"{path} expected one {wanted} stage")
        return
    if type(pattern) is WindowExecution:
        _match(Contains({"stage": Kind.NONEMPTY, "nReturned": Number(pattern.returned, True)}), value, env, path)
        current = value
        while type(current) is dict and type(current.get("stage")) is str:
            if current["stage"] == "window":
                return _match(Number(pattern.returned, True), current.get("nReturned"), env, path + ".window")
            current = current.get("inputStage")
        raise Violation(f"{path} missing an executed slot-based window stage")
    if type(pattern) is OrderedDocument:
        if type(value) is not dict or list(value) != list(pattern.fields):
            raise Violation(f"{path} expected key order {list(pattern.fields)}")
        return _match(pattern.fields, value, env, path)
    if type(pattern) is OnlyValue:
        if type(value) is not dict or len(value) != 1:
            raise Violation(f"{path} expected a single map entry")
        return _match(pattern.pattern, next(iter(value.values())), env, path + ".value")
    if type(pattern) is ReplicaShardResult:
        if type(value) is not dict or len(value) != 1:
            raise Violation(f"{path} expected a single replicated shard")
        key, payload = next(iter(value.items()))
        if type(key) is not str or key.count("/") != 1 or key.startswith("/"):
            raise Violation(f"{path} missing shard connection string")
        hosts = key.split("/", 1)[1].split(",")
        expected = [resolve(member, env) for member in pattern.members]
        if (len(set(hosts)) != len(pattern.members) or not all(hosts)
                or sorted(hosts) != sorted(expected)):
            raise Violation(f"{path} expected all shard members once")
        return _match(pattern.result, payload, env, path + ".shard")
    if type(pattern) is ShardResult:
        member = resolve(pattern.member, env)
        if type(value) is not dict or len(value) != 1 or not Kind.NONEMPTY.accepts(member):
            raise Violation(f"{path} expected a single shard response")
        label, payload = next(iter(value.items()))
        if type(label) is not str or "/" not in label:
            raise Violation(f"{path} missing shard connection string")
        prefix, address = label.split("/", 1)
        if not prefix or address != member:
            raise Violation(f"{path} expected the local shard member")
        return _match(pattern.result, payload, env, path + ".shard")
    if type(pattern) is ShardResults:
        if type(value) is not dict:
            raise Violation(f"{path} expected a shard document")
        remaining = {}
        for entry in (*pattern.required, *pattern.optional):
            address = resolve(entry.member, env)
            if not Kind.NONEMPTY.accepts(address) or address in remaining:
                raise Violation(f"{path} invalid or repeated owner")
            remaining[address] = entry
        excluded = set()
        for ref in pattern.excluded:
            address = resolve(ref, env)
            if not Kind.NONEMPTY.accepts(address) or address in remaining or address in excluded:
                raise Violation(f"{path} invalid or repeated excluded owner")
            excluded.add(address)
        labels = set()
        for key, reply in value.items():
            if type(key) is not str or "/" not in key:
                raise Violation(f"{path} missing shard connection string")
            label, address = key.split("/", 1)
            if address in excluded:
                raise Violation(f"{path} excluded shard returned a result")
            if label in labels or address not in remaining:
                raise Violation(f"{path} repeated or unexpected shard")
            labels.add(label)
            _match(remaining.pop(address), {key: reply}, env, path + "." + label)
        if any(entry in pattern.required for entry in remaining.values()):
            raise Violation(f"{path} missing required shard")
        return
    if type(pattern) is DatabaseListing:
        if type(value) is not list:
            raise Violation(f"{path} expected an array of databases")
        names = set()
        for i, item in enumerate(value):
            if pattern.names_only:
                _match(Kind.NONEMPTY, item, env, f"{path}[{i}]")
                name = item
            else:
                document = Contains({"name": Kind.NONEMPTY, "sizeOnDisk": Kind.NONNEGATIVE, "empty": Kind.BOOLEAN})
                _match(document, item, env, f"{path}[{i}]")
                name = item["name"]
            if name in names:
                raise Violation(f"{path} repeated a database name")
            names.add(name)
        if (pattern.name in names) != pattern.present:
            raise Violation(f"{path} unexpected membership for {pattern.name}")
        return
    if type(pattern) is UniqueKeys:
        if type(value) is dict:
            return
        if type(value) is MapFields and len({k for k, _ in value.pairs}) == len(value.pairs):
            return
        raise Violation(f"{path} expected distinct BSON names")
    if type(pattern) in (NamedEntry, AddressMap):
        entries = (pattern,) if type(pattern) is NamedEntry else pattern.entries
        addresses = {}
        for entry in entries:
            key = resolve(entry.key, env)
            if not Kind.NONEMPTY.accepts(key):
                raise Violation(f"{path} expected a nonempty member address")
            if key in addresses:
                raise Violation(f"{path} repeated member address")
            addresses[key] = entry.value
        if type(value) is MapFields:
            seen = set()
            for key, item in value.pairs:
                if key not in addresses:
                    raise Violation(f"{path} unexpected mapped address")
                _match(addresses[key], item, env, path + ".value")
                seen.add(key)
            if seen != addresses.keys():
                raise Violation(f"{path} incomplete address mapping")
            return
        return _match(addresses, value, env, path)
    if type(pattern) is WallFloor:
        earlier = [resolve(bound, env) for bound in pattern.bounds]
        if (Kind.WALL_TIME.accepts(value) and
                all(Kind.WALL_TIME.accepts(v) and v.value <= value.value for v in earlier)):
            return
        raise Violation(f"{path} outside the member's write interval")
    if type(pattern) is LastField:
        if type(value) is not dict or not value or next(reversed(value)) != pattern.last:
            raise Violation(f"{path} must end with {pattern.last}")
        return _match(pattern.fields, value, env, path)
    if type(pattern) is DateInterval:
        if Kind.WALL_TIME.accepts(value) and pattern.low < value.value < pattern.high:
            return
        raise Violation(f"{path} outside the required date interval")
    if type(pattern) is ServerDuration:
        if Kind.NONNEGATIVE_NUMBER.accepts(value) and value >= pattern.minimum:
            return
        raise Violation(f"{path} requires a reported duration of at least {pattern.minimum} ms")
    if type(pattern) is DurationDifference:
        baseline = resolve(pattern.baseline, env)
        if Kind.POSITIVE_INT64.accepts(value) and abs(value - baseline - pattern.expected) < pattern.tolerance:
            return
        raise Violation(f"{path} outside paired timing window, baseline {baseline} us, observed {value} us")
    if type(pattern) is ElapsedMillis:
        if Kind.COUNTER.accepts(value) and value >= pattern.minimum:
            return
        raise Violation(f"{path} requires an elapsed interval of at least {pattern.minimum} ms")
    if type(pattern) is WithinDelay:
        initial = resolve(pattern.initial, env)
        if Kind.WALL_TIME.accepts(value) and 0 <= value.value - initial.value < pattern.milliseconds:
            return
        raise Violation(f"{path} outside the retention interval")
    if type(pattern) is WallDelay:
        initial = resolve(pattern.initial, env)
        if Kind.WALL_TIME.accepts(value) and value.value >= initial.value + pattern.milliseconds:
            return
        raise Violation(f"{path} did not reach the minimum retention interval")
    if type(pattern) is ConfigReplyVersion:
        if type(value) is not int or not 0 < value < 2**31:
            raise Violation(f"{path} expected a positive int32 configuration revision")
        return _match(pattern.expected, value, env, path)
    if type(pattern) is ConfigVersion:
        pattern = Number(resolve(pattern, env), True)
    if type(pattern) is DiskMiB:
        size = resolve(pattern.octets, env)
        if Kind.COUNTER.accepts(size) and Kind.COUNTER.accepts(value) and value == size // (1 << 20):
            return
    if type(pattern) is Capacity:
        used = resolve(pattern.used, env)
        if Kind.NONNEGATIVE_NUMBER.accepts(used) and Kind.NONNEGATIVE_NUMBER.accepts(value) and 0 < used <= value:
            return
    if type(pattern) is HexObjectId:
        bound = resolve(pattern.reference, env)
        if (not Kind.OBJECT_ID.accepts(bound) or type(value) is not str
                or value.lower() != bound.data.hex()):
            raise Violation(f"{path} expected the hexadecimal service identifier")
        return
    if type(pattern) is CommandErrorCode:
        reply = resolve(pattern.reply, env)
        _match(Contains({"ok": Number(0), "errmsg": Kind.NONEMPTY,
                         "code": IfPresent(Kind.NONNEGATIVE_INT32)}), reply, env, path)
        # mongoc-rpc.c maps a server ProtocolError to CommandNotFound.
        # Only a missing or zero code invokes MONGOC_ERROR_QUERY_FAILURE.
        code = reply.get("code", 0)
        pattern = Number({17: 59, 0: 17}.get(code, code), True)
    if type(pattern) is SameInteger:
        bound = resolve(pattern.reference, env)
        if not Kind.INTEGER.accepts(bound):
            raise Violation(f"{path} expected a previously bound integer")
        pattern = Number(bound, True)
    if type(pattern) in (Ref, CollectionOf, RecordAt):
        pattern = resolve(pattern, env)
    if type(pattern) is AppliedDelay:
        earlier = resolve(pattern.earlier, env)
        if (Kind.LOGICAL_TIME.accepts(earlier) and Kind.LOGICAL_TIME.accepts(value)
                and (value.value >> 32) - (earlier.value >> 32) >= pattern.minimum):
            return
        raise Violation(f"{path} insufficient applied timestamp gap")
    if type(pattern) is SyncWarning:
        target = resolve(pattern.target, env)
        if (Kind.NONEMPTY.accepts(target) and type(value) is str
                and value == f'requested member "{target}" is more than 10 seconds behind us'):
            return
        raise Violation(f"{path} expected the lag warning for the requested member")
    if type(pattern) is SnapshotWindow:
        check(TimeFloor(pattern.seed), value, env, path)
        check(EarlierTime(pattern.uncommitted), value, env, path)
        return
    if type(pattern) is EarlierTime:
        upper = resolve(pattern.upper, env)
        if Kind.LOGICAL_TIME.accepts(upper) and Kind.LOGICAL_TIME.accepts(value) and value.value < upper.value:
            return
    if type(pattern) in (TimeFloor, LaterTime):
        lower = resolve(pattern.lower, env)
        if (Kind.LOGICAL_TIME.accepts(lower) and Kind.LOGICAL_TIME.accepts(value)
                and value.value >= lower.value + int(type(pattern) is LaterTime)):
            return
    if type(pattern) is Advanced:
        previous = resolve(pattern.previous, env)
        kind = Kind.COUNTER if pattern.previous.kind is Kind.COUNTER else Kind.NONNEGATIVE
        if kind.accepts(previous) and kind.accepts(value) and value >= previous + pattern.minimum:
            return
    if type(pattern) is Metric:
        previous = resolve(pattern.previous, env)
        kind = Kind.COUNTER if pattern.previous.kind is Kind.COUNTER else Kind.NONNEGATIVE
        if kind.accepts(previous) and kind.accepts(value):
            if pattern.delta is None and value >= previous:
                return
            if type(pattern.delta) is int and pattern.delta >= 0 and value == previous + pattern.delta:
                return
    if type(pattern) is WriteNumber and Kind.TXN_NUMBER.accepts(value):
        session = resolve(pattern.session, env)
        for previous, number in reversed(pattern.prior):
            if resolve(previous, env) == session:
                _match(Increment(number, 1), value, env, path)
                return
        return
    if type(pattern) is DistributedBytes:
        average = resolve(pattern.mean, env)
        if not Kind.NONNEGATIVE_NUMBER.accepts(average):
            raise Violation(f"{path} invalid bound average")
        return _match(Number(pattern.count * average, True), value, env, path)
    if type(pattern) is Increment:
        baseline = resolve(pattern.base, env)
        if not Kind.COUNTER.accepts(baseline) or type(pattern.amount) is not int or pattern.amount < 0:
            raise Violation(f"{path} invalid counter increment")
        if Kind.COUNTER.accepts(value) and value == baseline + pattern.amount:
            return
    if type(pattern) is LaterElection:
        previous = resolve(pattern.previous, env)
        if Kind.OBJECT_ID.accepts(previous) and Kind.OBJECT_ID.accepts(value) and previous.data < value.data:
            return
    if type(pattern) is DifferentFrom:
        _match(pattern.previous.kind, value, env, path)
        if value == resolve(pattern.previous, env):
            raise Violation(f"{path} reused {pattern.previous.name}")
        return
    if type(pattern) is DuplicateInserts:
        if type(value) is not list or len(value) != pattern.count:
            raise Violation(f"{path} expected {pattern.count} duplicate inserts")
        for i, op in enumerate(value):
            if (type(op) is not dict or tuple(op) != ("insert", "document")
                    or type(op["insert"]) is not int or op["insert"] != 0
                    or type(op["document"]) is not dict or tuple(op["document"]) != ("_id",)
                    or type(op["document"]["_id"]) is not int or op["document"]["_id"] != 1):
                raise Violation(f"{path}[{i}] incorrect duplicate insert")
        return
    if type(pattern) is DuplicateErrors:
        expected = pattern.attempted - pattern.successes
        if type(value) is not dict or len(value) != expected:
            raise Violation(f"{path} expected {expected} indexed write errors")
        for key, error in value.items():
            # The BSON reader rejects duplicate names. A canonical decimal
            # key in range and the exact cardinality define the whole set.
            if (type(key) is not str or not 1 <= len(key) <= 6 or not key.isascii() or not key.isdecimal()
                    or key != str(int(key)) or int(key) >= pattern.attempted):
                raise Violation(f"{path} unexpected bulk error key")
            if (type(error) is not dict or set(error) != {"code", "details", "message"}
                    or type(error["code"]) is not int or error["code"] != 11000
                    or type(error["details"]) is not dict or type(error["message"]) is not str):
                raise Violation(f"{path}[{key}] invalid duplicate key error")
        if not any(error["message"] for error in value.values()):
            raise Violation(f"{path} expected at least one duplicate key diagnostic")
        return
    if type(pattern) is BulkGenerated:
        if type(value) is not list or len(value) != pattern.count:
            raise Violation(f"{path} expected {pattern.count} generated inserts")
        seen = set()
        for i, op in enumerate(value):
            if (type(op) is not dict or tuple(op) != ("insert", "document")
                    or type(op["insert"]) is not int or op["insert"] != 0):
                raise Violation(f"{path}[{i}] incorrect insert shape or namespace")
            row = op["document"]
            if (type(row) is not dict or tuple(row) != ("_id", "a") or row["a"] != "b"
                    or not Kind.OBJECT_ID.accepts(row["_id"]) or row["_id"].data in seen):
                raise Violation(f"{path}[{i}] expected fresh ObjectId first and original field")
            seen.add(row["_id"].data)
        return
    if type(pattern) is RecordBatch:
        _match([{"_id": i, "$recordId": Kind.INT64} for i in range(pattern.count)], value, env, path)
        if len({row["$recordId"] for row in value}) != pattern.count:
            raise Violation(f"{path} reused a physical record ID")
        return
    if type(pattern) is Bind:
        if pattern.name in env:
            raise Violation(f"{path} handle already bound {pattern.name}")
        _match(pattern.kind, value, env, path)
        if pattern.fresh and value in env.values():
            raise Violation(f"{path} reused value for fresh handle {pattern.name}")
        env[pattern.name] = value
        return
    if type(pattern) in (Kind, NamespaceIn, Privileges, GrantedActions, LocalActions, RecordMean):
        if pattern.accepts(value):
            return
    elif type(pattern) is OneOf:
        matches, failures = [], []
        for index, candidate in enumerate(pattern.choices):
            trial = dict(env)
            try:
                _match(candidate, value, trial, path)
                matches.append((index, trial))
            except Violation as error:
                failures.append(str(error))
        if len(matches) != 1:
            raise Violation(f"{path} expected one alternative, matched {len(matches)} {failures}")
        index, trial = matches[0]
        if pattern.agreement is not None:
            # All predicates were evaluated independently. Compare only their
            # positions, never values or review results. The tuple key cannot
            # be referenced by a command or used as a BSON handle.
            key = ("agreement", pattern.agreement)
            position = ("choice", index)
            if trial.setdefault(key, position) != position:
                raise Violation(f"{path} inconsistent outcomes for {pattern.agreement}")
        env.update(trial)
        return
    elif type(pattern) is ShardErrorMessages:
        if pattern.accepts(value):
            return
    elif type(pattern) is Diagnostic:
        if type(value) is str and value and all(f.lower() not in value.lower() for f in pattern.excluded):
            return
        raise Violation(f"{path} empty diagnostic or prohibited input")
    elif type(pattern) is OmitSpelling:
        if type(value) is str and value and pattern.text not in value:
            return
    elif type(pattern) is MessageWording:
        if type(value) is str and pattern.required in value and pattern.excluded not in value:
            return
    elif type(pattern) is AsciiLog:
        if type(value) is str and value.isascii() and value.startswith(pattern.prefix):
            if pattern.truncated and len(value) == pattern.limit + 3 and value.endswith("..."):
                return
            if not pattern.truncated and 0 < len(value) <= pattern.limit and not value.endswith("..."):
                return
    elif type(pattern) is LogPrefix:
        full = resolve(pattern.full, env)
        if type(full) is not str:
            raise Violation(f"{path} expected a full log string")
        raw = full.encode("utf-8")
        # A prefix of a valid string can only contain an incomplete
        # sequence at the very end.
        expected = (raw[:pattern.limit].decode("utf-8", "ignore") + "..."
                    if len(raw) > pattern.limit else full)
        _match(expected, value, env, path)
        return
    elif type(pattern) is TextIncludes:
        if (type(value) is str and pattern.fragments and
                all(type(f) is str and f and f in value for f in pattern.fragments)):
            return
    elif type(pattern) is RepeatedText:
        if type(value) is str and len(value) == pattern.size and value.count(pattern.char) == pattern.size:
            return
        raise Violation(f"{path} incorrect repeated {pattern.char!r} payload of length {pattern.size}")
    elif type(pattern) is Code and type(value) is Code:
        _match(pattern.text, value.text, env, path + ".code")
        _match(pattern.scope, value.scope, env, path + ".scope")
        return
    elif type(pattern) is NumericBound:
        if type(value) in (int, Long, float) and (type(value) is not int or -(2**31) <= value < 2**31):
            # Do not round a BSON int64 through binary64 near 2**53.
            if (value <= pattern.value if pattern.operator == "$$lte" else value >= pattern.value):
                return
    elif type(pattern) is Number:
        types = (int, Long) if pattern.integral else (int, Long, float)
        if type(value) in types and value == pattern.value:
            return
    elif type(pattern) is Distance:
        if type(value) in (int, Long, float) and pattern.low <= value <= pattern.high:
            return
    elif type(pattern) in (dict, Contains) and type(value) is dict:
        if type(pattern) is Contains:
            for key in pattern.absent:
                if key in value:
                    raise Violation(f"{path}.{key} must be absent")
            if pattern.payload_beyond and not any(
                    key not in pattern.payload_beyond and val not in (None, "", {}, []) for key, val in value.items()):
                raise Violation(f"{path} missing diagnostic information")
            if pattern.conflict_groups:
                # A trial has only a shell diagnostic. For a real conversion
                # the driver case also constrains the field name below.
                arrays = [v for v in value.values() if type(v) is list and
                          any(type(item) is dict and "ids" in item for item in v)]
                if len(arrays) != 1:
                    raise Violation(f"{path} expected one array of duplicate groups")
                groups = [Contains({"ids": Bag(list(ids))}) for ids in pattern.conflict_groups]
                _match(Bag(groups), arrays[0], env, path + ".conflicts")
            fields = pattern.fields
        else:
            fields = pattern
            extra = set(value).difference(fields)
            if extra:
                raise Violation(f"{path} unexpected keys {sorted(extra)}")
        for key, expected in fields.items():
            if type(expected) is IfPresent:
                if key not in value:
                    continue
                expected = expected.pattern
            if key not in value:
                raise Violation(f"{path}.{key} missing")
            _match(expected, value[key], env, f"{path}.{key}")
        return
    elif type(pattern) is SessionRows:
        selected = {}
        row = Contains({"_id": Contains({"id": Kind.UUID, "uid": Kind.BINARY}), "lastUse": Kind.WALL_TIME})
        _match(Elements(row, minimum=len(pattern.cursors)), value, env, path)
        for item in value:
            key = item["_id"]
            if key["id"] in selected:
                raise Violation(f"{path} duplicate local session")
            selected[key["id"]] = key["uid"]
        owners = set()
        for session, owner in pattern.cursors:
            key = resolve(session, env)
            if key not in selected:
                raise Violation(f"{path} missing active cursor session")
            _match(owner, selected[key], env, f"{path}._id.uid")
            owners.add(selected[key])
        if not pattern.all_users and set(selected.values()) != owners:
            raise Violation(f"{path} unexpected session owner")
        return
    elif type(pattern) is Elements:
        if type(value) is list and len(value) >= pattern.minimum and (pattern.first is None or value):
            witnessed = pattern.some is None
            for i, item in enumerate(value):
                trial = dict(env)
                _match(pattern.member, item, trial, f"{path}[{i}]")
                if i == 0 and pattern.first is not None:
                    _match(pattern.first, item, trial, f"{path}[0]")
                if not witnessed:
                    candidate = dict(trial)
                    try:
                        _match(pattern.some, item, candidate, f"{path}[{i}]")
                    except Violation:
                        pass
                    else:
                        if candidate != trial:
                            raise Violation(f"{path} cannot bind values in a variable-length array")
                        witnessed = True
                if trial != env:
                    raise Violation(f"{path} cannot bind values in a variable-length array")
            if not witnessed:
                raise Violation(f"{path} missing required member")
            return
    elif type(pattern) is Total:
        parts = [resolve(ref, env) for ref in pattern.parts]
        if (parts and all(Kind.NONNEGATIVE_NUMBER.accepts(n) for n in parts)
                and Kind.NONNEGATIVE_NUMBER.accepts(value) and value == sum(parts)):
            return
    elif type(pattern) is VersionString:
        patch = resolve(pattern.patch, env)
        prefix = f"8.0.{patch}"
        if (Kind.NONNEGATIVE.accepts(patch) and type(value) is str and value.startswith(prefix)
                and (len(value) == len(prefix) or not value[len(prefix)].isdigit())):
            return
    elif type(pattern) is ConcernLog:
        # No diagnostic includes any log record, even on failure.
        if type(value) is not list or len(value) > 1024 or not all(type(line) is str for line in value):
            raise Violation(f"{path} expected bounded log strings")
        matching = list(concern_entries(value, pattern.command, pattern.comment))
        if len(matching) != 1:
            raise Violation(f"{path} expected one tagged concern record, found {len(matching)}")
        try:
            _match(Contains(pattern.effective, ("errCode",)), matching[0], {}, path)
        except Violation:
            raise Violation(f"{path} incorrect concern or provenance for {pattern.command}") from None
        return
    elif type(pattern) is RotationEntries:
        _match(LogEntries(pattern.total), value, env, path)
        if not diagnostic_commands(value, pattern.commands):
            raise Violation(f"{path} expected the ordered diagnostic operations across rotation")
        return
    elif type(pattern) is LogEntries:
        total = resolve(pattern.total, env)
        if (Kind.NONNEGATIVE.accepts(total) and type(value) is list
                and len(value) == min(total, 1024) and all(valid_record(item) for item in value)):
            return
        raise Violation(f"{path} expected a bounded buffer of structured log records")
    elif type(pattern) is SortedCommands:
        if (type(value) is not dict or not value
                or any(type(k) is not str or not k or type(v) is not dict for k, v in value.items())
                or list(value) != sorted(value)):
            raise Violation(f"{path} expected sorted command descriptors")
        _match(pattern.members, value, env, path)
        return
    elif type(pattern) is CommandList:
        _match(ok(), value, env, path)
        for listing in value.values():
            if type(listing) is dict or (type(listing) is list and all(type(n) is str for n in listing)):
                if set(pattern.required).issubset(listing):
                    return
        raise Violation(f"{path} lacks a list advertising {pattern.required!r}")
    elif type(pattern) is Labels:
        if (type(value) is list and all(type(v) is str for v in value)
                and set(pattern.required) <= set(value)
                and not set(pattern.forbidden).intersection(value)):
            return
    elif type(pattern) is list and type(value) is list:
        optional = [i for i, term in enumerate(pattern) if type(term) is IfPresent]
        if len(optional) > 1:
            raise Violation(f"{path} ambiguous optional array positions")
        if optional:
            [i] = optional
            item = [pattern[i].pattern] if len(value) == len(pattern) else []
            pattern = pattern[:i] + item + pattern[i + 1:]
        if len(value) != len(pattern):
            raise Violation(f"{path} expected {len(pattern)} elements, got {len(value)}")
        for index, (expected, actual) in enumerate(zip(pattern, value)):
            _match(expected, actual, env, f"{path}[{index}]")
        return
    elif type(pattern) is CatalogPage and type(value) is list:
        # Retain only positions in the precomputed specification. The tuple
        # key and this state cannot be used as handles in a later command.
        positions = {m.fields["name"]: i for i, m in enumerate(pattern.members)}
        key = ("catalog", pattern.label, tuple(positions))
        seen = set(env.get(key, ()))
        if len(seen) != pattern.offset or len(value) != pattern.size:
            raise Violation(f"{path} expected {pattern.size} entries at offset {pattern.offset}")
        for index, entry in enumerate(value):
            name = entry.get("name") if type(entry) is dict else None
            if type(name) is not str or name not in positions or positions[name] in seen:
                raise Violation(f"{path}[{index}] unknown or repeated catalog name")
            position = positions[name]
            trial = dict(env)
            _match(pattern.members[position], entry, trial, f"{path}[{index}]")
            if trial != env:
                raise Violation(f"{path} catalog entries must be ground")
            seen.add(position)
        env[key] = tuple(sorted(seen))
        return
    elif type(pattern) is NamedParameters and type(value) is list:
        seen = set()
        for i, row in enumerate(value):
            name = row.get("_id") if type(row) is dict else None
            if type(name) is not str or not name or name in seen:
                raise Violation(f"{path}[{i}] invalid or repeated parameter name")
            seen.add(name)
            if name in pattern.selected:
                _match(pattern.selected[name], row, env, f"{path}[{i}]")
            elif not pattern.wildcard or name in pattern.excluded:
                raise Violation(f"{path}[{i}] unrequested parameter")
        if not seen.issuperset(pattern.selected):
            raise Violation(f"{path} missing parameters {sorted(pattern.selected.keys() - seen)}")
        return
    elif type(pattern) is Scores and type(value) is list:
        _match(Bag(pattern.members), value, env, path)
        scores = [v.get(pattern.field) for v in value]
        if not all(Kind.FINITE_NUMBER.accepts(n) for n in scores):
            raise Violation(f"{path} expected numeric text scores")
        if any(left < right for left, right in zip(scores, scores[1:])):
            raise Violation(f"{path} scores are not descending")
        return
    elif type(pattern) in (FrequentValues, LongFrequencies) and type(value) is list:
        top = sorted(pattern.counts.values(), reverse=True)[:pattern.limit]
        if len(value) != len(top):
            raise Violation(f"{path} wrong number of frequent keys")
        seen = set()
        for i, item in enumerate(value):
            key = item.get("value") if type(item) is dict else None
            k = key.get(pattern.field) if type(key) is dict else None
            if (type(k) not in (int, Long) or set(key) != {pattern.field} or k in seen
                    or k not in pattern.counts or pattern.counts[k] < top[-1]):
                raise Violation(f"{path}[{i}] unexpected or repeated key")
            seen.add(k)
            if type(pattern) is LongFrequencies and type(k) is not int:
                raise Violation(f"{path}[{i}] changed type of key")
            n = pattern.counts[k]
            if type(pattern) is LongFrequencies and n != top[i]:
                raise Violation(f"{path}[{i}] frequencies must be nonincreasing")
            count = Long(n) if type(pattern) is LongFrequencies else Number(n, True)
            _match(count, item.get("frequency"), env, f"{path}[{i}].frequency")
        if sorted((pattern.counts[k] for k in seen), reverse=True) != top:
            raise Violation(f"{path} omitted a more frequent value")
        return
    elif type(pattern) is CarryRows and type(value) is list:
        source = {row["_id"]: row for row in pattern.members}
        carried = None
        for index, actual in enumerate(value):
            key = actual.get("_id") if type(actual) is dict else None
            if type(key) is not int or key not in source:
                raise Violation(f"{path}[{index}] invalid or repeated fill ID")
            original = source.pop(key)
            if original.get(pattern.field) is not None:
                carried = original[pattern.field]
            _match({**original, pattern.field: carried}, actual, env, f"{path}[{index}]")
        if source:
            raise Violation(f"{path} missing {len(source)} original fill rows")
        return
    elif type(pattern) is SampleTrial and type(value) is list:
        marker = ("sample", "release-trials")
        ordinal, seen = env.get(marker, (0, ()))
        if ordinal + 1 != pattern.ordinal or len(value) != pattern.count:
            raise Violation(f"{path} wrong draw number or sample size")
        current = set()
        for i, row in enumerate(value):
            key = row.get("_id") if type(row) is dict else None
            if type(key) is not int or not 0 <= key < pattern.POPULATION or key in current:
                raise Violation(f"{path}[{i}] repeated or unknown sample ID")
            _match(pattern.member(key), row, env, f"{path}[{i}]")
            current.add(key)
        if pattern.final:
            # The final census must never provide the missing reach.
            if len(seen) < pattern.MINIMUM:
                raise Violation(f"{path} reached {len(seen)} distinct IDs across {ordinal} small draws")
        else:
            seen = tuple(sorted(current.union(seen)))
        env[marker] = (pattern.ordinal, seen)
        return
    elif type(pattern) in (Sample, SamplePage) and type(value) is list:
        page = type(pattern) is SamplePage
        sample = pattern.members if page else pattern
        count = pattern.size if page else sample.count
        if count is not None and len(value) != count:
            raise Violation(f"{path} expected {count} sampled documents")
        available = {row["_id"]: i for i, row in enumerate(sample.population)}
        seen = set()
        if page:
            # Keep indices into the frozen population. These are private
            # predicate state and cannot become request values.
            label = ("sample", pattern.label, sample.count, tuple(available))
            seen.update(env.get(label, ()))
            if len(seen) != pattern.offset:
                raise Violation(f"{path} expected draw offset {pattern.offset}")
        for index, doc in enumerate(value):
            key = doc.get("_id") if type(doc) is dict else None
            if type(key) is not int or key not in available or available[key] in seen:
                raise Violation(f"{path}[{index}] invalid or repeated sample ID")
            trial = dict(env)
            position = available[key]
            _match(sample.population[position], doc, trial, f"{path}[{index}]")
            if trial != env:
                raise Violation(f"{path} sample cannot bind a handle")
            seen.add(position)
        if page:
            env[label] = tuple(sorted(seen))
        return
    elif type(pattern) is IndexSpecs:
        _match(pattern.expected, value, env, path)
        specs = resolve(pattern.previous, env)
        if type(specs) is not list or not specs or any(type(s) is not dict for s in specs):
            raise Violation(f"{path} missing prior index specifications")
        return _match(Bag([Contains({"spec": s}, ("indexBuildInfo", "buildUUID")) for s in specs]),
                      value, env, path)
    elif type(pattern) is IndexFindings and type(value) is list:
        left = set(pattern.namespaces)
        if not (0 < len(value) < len(left) if pattern.truncated else len(value) == len(left)):
            raise Violation(f"{path} unexpected count of index findings")
        name = pattern.index.char * pattern.index.size
        for i, item in enumerate(value):
            ns = item.get("ns") if type(item) is dict else None
            if type(ns) is not str or ns not in left:
                raise Violation(f"{path}[{i}] invalid or repeated index namespace")
            left.remove(ns)
            trial = dict(env)
            _match(pattern.error, item, trial, f"{path}[{i}]")
            detail = item.get("errmsg")
            if type(detail) is not str or name not in detail or trial != env:
                raise Violation(f"{path}[{i}] incorrect index identification")
        return
    elif type(pattern) is KeyUpdates and type(value) is list:
        by_id = {}
        for row in value:
            selector = row.get("q") if type(row) is dict else None
            if (type(selector) is not dict or set(selector) != {"_id"}
                    or not Kind.UUID.accepts(selector["_id"]) or selector["_id"] in by_id):
                raise Violation(f"{path} missing or duplicate key selector")
            by_id[selector["_id"]] = row
        keys = [resolve(s.fields["q"]["_id"], env) for s in pattern.statements]
        if len(set(keys)) != len(keys) or set(keys) != set(by_id):
            raise Violation(f"{path} wrong key selection")
        return _match(pattern.statements, [by_id[key] for key in keys], env, path)
    elif type(pattern) is GeneratedIds:
        return pattern.verify(value, path)
    elif type(pattern) is PreferredPartition:
        return pattern.verify(value, path)
    elif type(pattern) is Bag and type(value) is list:
        remaining = list(value)
        for member in pattern.members:
            # A named shard can identify the failed metric even when the
            # result is unordered. Never use a partial match for acceptance.
            shard = member.fields.get("shardName") if type(member) is Contains else None
            diagnostics = []
            for i, actual in enumerate(remaining):
                trial = dict(env)
                try:
                    _match(member, actual, trial, path)
                except Violation as exc:
                    if type(shard) is str and type(actual) is dict and actual.get("shardName") == shard:
                        diagnostics.append(str(exc))
                    continue
                if trial != env:
                    raise Violation(f"{path} cannot bind a value in an unordered result")
                remaining.pop(i)
                break
            else:
                if len(diagnostics) == 1:
                    raise Violation(f"shard {shard!r} failed {diagnostics[0]}")
                raise Violation(f"{path} missing member {member!r}")
        if remaining:
            raise Violation(f"{path} extra members {remaining!r}")
        return
    elif type(pattern) is DecimalResult:
        from .numeric_order import key
        if type(value) is Decimal128 and key(value) == key(pattern.expected):
            return
    elif type(pattern) is float and type(value) is float and isnan(pattern) and isnan(value):
        return
    elif type(pattern) is type(value) and pattern == value:
        return
    raise Violation(f"{path} expected {pattern!r}, got {type(value).__name__} {value!r}")


def same_pattern(left, right):
    """Structural equality of predicates, keeping numeric widths and BSON field order."""
    cls = type(left)
    if cls is not type(right):
        return False
    if cls is str or cls is int or cls is Long or cls is bool or left is None or cls is bytes:
        return left == right
    if cls is dict:
        if len(left) != len(right):
            return False
        for (k, a), (other, b) in zip(left.items(), right.items()):
            if not same_pattern(k, other) or not same_pattern(a, b):
                return False
        return True
    if cls is tuple or cls is list:
        if len(left) != len(right):
            return False
        for a, b in zip(left, right):
            if not same_pattern(a, b):
                return False
        return True
    if cls is float:
        return left == right or (isnan(left) and isnan(right))
    if is_dataclass(left):
        return all(same_pattern(getattr(left, f.name), getattr(right, f.name)) for f in fields(left))
    return left == right


def check(pattern: Any, value: Any, bindings: dict, path="reply"):
    """Publish bindings atomically after the entire observation passes."""
    pending = dict(bindings)
    _match(pattern, value, pending, path)
    bindings.update(pending)


@dataclass(frozen=True)
class SourceReview:
    rule: str
    expect: Contains | OneOf


@dataclass(frozen=True)
class ProcessExit:
    """The owned server must close the stream and exit with the indicated status."""
    status: int
    optional_reply: Contains


@dataclass(frozen=True)
class InterruptCommit:
    """Dispatch the acknowledged command, then interrupt without reading."""
    delay_ms: int
    member: str = "both"


@dataclass(frozen=True)
class Step:
    rules: tuple[str, ...]
    request: dict
    expect: Contains | OneOf | CommandList | ProcessExit | InterruptCommit | None
    sequence: str | tuple[str, ...] | None = None
    flags: int = 0
    reopen_before: bool = False
    review: SourceReview | None = None
    pending: Contains | OneOf | None = None
    preserve: tuple[str, ...] = ()
    # Send this command on a second socket before N earlier completions.
    start_before: int = 0
    # Only the router profile can also address its own config server.
    on_member: bool = False
    # A single intentionally mistyped request path. Requires command failure.
    invalid_type: str | None = None

    @property
    def command(self):
        return next(iter(self.request))


@dataclass(frozen=True)
class History:
    name: str
    steps: tuple[Step, ...]
    profile: str = "standalone"


def ok(**fields):
    return Contains({"ok": Number(1), **fields}, ("writeErrors", "writeConcernError"))


def fail(code=None):
    if code is None:
        return Contains({"ok": Number(0), "code": IfPresent(Kind.INTEGER),
                         "errmsg": IfPresent(Kind.NONEMPTY)})
    return Contains({"ok": Number(0), "code": Number(code, integral=True), "errmsg": Kind.NONEMPTY})
