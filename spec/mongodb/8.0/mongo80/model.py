"""Compile a request history to server obligations, before a target exists."""

from copy import deepcopy
from dataclasses import dataclass, field, replace

from . import aggregation, catalog, collation, crud_options, joins, query, reads, schema, sort_keys, writes
from .catalog import Catalog
from .expressions import ExpressionFailure, selector as expression_selector
from .query import fields, nat, simple
from .terms import Bag, Bind, CatalogPage, Contains, History, Kind, Long, NamespaceIn, Number, Ref, Sample, Step
from .terms import CarryRows, OneOf, SamplePage, Scores, SourceReview, fail, ok, require


@dataclass(frozen=True)
class LimitedPage:
    """The positive find limit was reached in the selected result."""
    remaining: list


@dataclass
class State:
    data: dict = field(default_factory=dict)
    record_ids: dict = field(default_factory=dict)
    live: dict = field(default_factory=dict)
    closed: set = field(default_factory=set)
    handles: int = 0
    durable: bool = False
    catalog: Catalog = field(default_factory=Catalog)


class Model:
    def __init__(self, name, collection, database="contract", *, profile="standalone"):
        require(profile in ("standalone", "replica"), "supported model deployment")
        self.profile = profile
        self.name = name
        self.collection = simple(collection)
        self.database = simple(database)
        self.state = State()
        self.steps = []

    def finish(self):
        require(self.steps and not self.state.live, "empty history or leaked cursors")
        require(self.steps[-1].expect is not None, "a silent write needs a following response")
        return History(self.name, tuple(self.steps), self.profile)

    def issue(self, request, *, sequence=None, flags=0, reopen_before=False, sources=None):
        require(type(request) is dict and request, "command document required")
        command = next(iter(request))
        require(sources is None or command == "aggregate" and type(sources) is dict,
                "foreign sources for aggregation only")
        require("$db" not in request, "database supplied by the model")
        require(flags in (0, 1, 2, 1 << 31), "unsupported request flags")
        silent = flags == 2
        if silent:
            require(command in ("insert", "update", "delete") and "writeConcern" in request,
                    "moreToCome requires an unacknowledged write")
        rules = {"wire.frame", "wire.body"}
        if command in ("insert", "find"):
            rules.add("wire.bson")
        if sequence is not None:
            require((command, sequence) in (("insert", "documents"), ("update", "updates"),
                                            ("delete", "deletes")), "invalid document sequence")
            rules.add("wire.sequence")
        if silent:
            rules.add("wire.silence")
        elif flags:
            rules.add("wire.checksum" if flags == 1 else "wire.optional")
        state = deepcopy(self.state)
        require(not state.record_ids or command == "find", "record identities require a quiescent collection")
        source = deepcopy(request)
        if command in catalog.COMMENT and "comment" in source:
            writes.validate(source.pop("comment"))
            rules.add("catalog.comment")
        if reopen_before:
            require(command == "find" and state.durable and not state.live,
                    "recovery needs a durable boundary and a fresh read")
            rules.add("storage.recover")
            state.closed.clear()
        if command in catalog.COMMANDS:
            require(not state.live and self.database.startswith("catalog_"),
                    "catalog transitions require an isolated database")
            if command == "collMod" and "writeConcern" in source:
                wc = source.pop("writeConcern")
                require(type(wc) is dict and wc == {"w": 1} and type(wc["w"]) is int,
                        "standalone acknowledged modification")
                rules.add("convert_index.concern")
            if command == "createIndexes" and "commitQuorum" in source:
                quorum = source.pop("commitQuorum")
                require(self.profile == "replica" and (quorum in ("votingMembers", "majority")
                        or type(quorum) is int and quorum in (0, 1)), "one voting member")
                rules.add("catalog.quorum")
            size = None
            if command == "listIndexes" and "cursor" in source:
                opts = source.pop("cursor")
                fields(opts, [], ["batchSize"])
                if opts:
                    size = nat(opts["batchSize"])
                    require(size > 0, "positive index batch")
            try:
                expect = state.catalog.transition(source, self.database, self.collection, state.data, rules)
            except schema.Invalid as error:
                require(command in ("create", "collMod"), "schema declaration")
                state = deepcopy(self.state)
                rules.discard("catalog.create")
                rules.add(str(error))
                expect = fail()
            handle = None
            if size is not None:
                members = tuple(expect.fields["cursor"].fields["firstBatch"].members)
                expect, handle = self._unordered_page(state, members, size, rules)
            state.durable = False
        elif command == "fsync":
            require(source == {"fsync": 1, "lock": False} and type(source["lock"]) is bool
                    and type(source[command]) is int, "only unlocked fsync")
            rules.add("storage.flush")
            state.durable = True
            expect, handle = ok(), None
        else:
            if command in ("find", "aggregate", "count", "distinct") and "readConcern" in source:
                rc = source.pop("readConcern")
                fields(rc, ["level"])
                require(rc["level"] in ("local", "available"), "unsharded standalone reads only")
                rules.add("read.concern")
            if command in ("insert", "update", "delete"):
                state.durable = False
                if "writeConcern" in source:
                    wc = source.pop("writeConcern")
                    fields(wc, ["w"], ["j", "wtimeout"])
                    require(type(wc["w"]) is int and wc["w"] in (0, 1), "standalone w")
                    require(type(wc.get("j", False)) is bool, "boolean j")
                    nat(wc.get("wtimeout", 0))
                    require(silent == (wc["w"] == 0) and not (silent and wc.get("j")),
                            "moreToCome must correspond to w zero without journaling")
                    rules.add("write.unack" if silent else "write.ack")
                    state.durable = wc.get("j", False)
                    if state.durable:
                        rules.add("storage.journal")
            expect, handle = self._transition(state, source, rules, sources)
            if silent:
                expect = None
        admin = command == "fsync" or command in catalog.ADMIN
        body = {**deepcopy(request), "$db": "admin" if admin else self.database}
        if command == "renameCollection":
            self.collection = source["to"].split(".", 1)[1]
        review = None
        if "cursor.limit_exhaust" in rules:
            cursor = expect.fields["cursor"]
            other = replace(cursor, fields={**cursor.fields, "id": Kind.LIVE_CURSOR})
            review = SourceReview("cursor.full_limit", replace(expect, fields={**expect.fields, "cursor": other}))
        self.steps.append(Step(tuple(sorted(rules)), body, expect, sequence, flags, reopen_before, review))
        self.state = state
        return handle

    def _transition(self, state, request, rules, sources):
        command = next(iter(request))
        argument = request[command]
        if command in ("hello", "ping"):
            fields(request, [command])
            require(type(argument) is int and argument == 1, "expected unit argument")
            rules.add("server." + command)
            if command == "ping":
                return ok(), None
            return ok(isWritablePrimary=True, minWireVersion=Kind.NONNEGATIVE,
                      maxWireVersion=Number(25, True), maxBsonObjectSize=Kind.POSITIVE,
                      maxMessageSizeBytes=Kind.POSITIVE, maxWriteBatchSize=Kind.POSITIVE), None
        if command == "getMore":
            fields(request, ["getMore", "collection"], ["batchSize"])
            require(request["collection"] == self.collection and type(argument) is Ref,
                    "getMore needs a cursor for this collection")
            size = nat(request.get("batchSize", 2**31 - 1))
            require(size > 0, "getMore needs a positive batch size")
            if argument.name in state.closed:
                rules.add("cursor.closed")
                return fail(43), None
            require(argument.name in state.live, "unbound cursor")
            rows = state.live.pop(argument.name)
            rules.add("cursor.more")
            if type(rows) in (CatalogPage, SamplePage):
                return self._unordered_page(state, rows.members, size, rules, rows, argument)
            if type(rows) is LimitedPage:
                return self._batch(state, rows.remaining, size, False, "nextBatch", rules, argument,
                                   limited=True)
            return self._batch(state, rows, size, False, "nextBatch", rules, argument)
        if command == "aggregate" and type(argument) is int and argument == 1:
            fields(request, ["aggregate", "pipeline", "cursor"], ["let"])
            fields(request["cursor"], [])
            require(sources is None, "inline source only")
            rules.add("documents.database")
            result = aggregation.database(request["pipeline"], rules, request.get("let"))
            require(len(result.members if type(result) is Bag else result) < 101, "one inline document batch")
            return ok(cursor=Contains({"id": Long(0), "ns": NamespaceIn(self.database), "firstBatch": result})), None
        require(argument == self.collection, "unexpected collection")
        default = state.catalog.default_collation
        crud_options.envelope(request, state.catalog, rules)
        if command == "findAndModify":
            require(not state.live, "concurrent updates not in this profile")
            if "hint" in request:
                hint = request.pop("hint")
                rules.add("atomic.hint")
                if hint == "not_installed":
                    require(hint not in state.catalog.indexes, "hint must be absent")
                    return fail(), None
                require(hint in ("_id_", {"_id": 1}), "only the primary index is modeled")
            request.pop("comment", None)
            bypass = request.pop("bypassDocumentValidation", False)
            require(type(bypass) is bool, "boolean bypass only")
            reject = state.catalog.constraint(state.data, rules, bypass)
            state.durable = False
            result = writes.find_and_modify(state.data, request, rules, reject, default,
                                            indexes=state.catalog.indexes)
            state.catalog.exists |= bool(state.data)
            return result, None
        if command == "killCursors":
            fields(request, ["killCursors", "cursors"])
            handles = request["cursors"]
            require(type(handles) is list and len(handles) == 1, "one cursor required")
            ref = handles[0]
            require(type(ref) is Ref and ref.name in state.live, "kill requires an open cursor")
            del state.live[ref.name]
            state.closed.add(ref.name)
            rules.add("cursor.kill")
            return ok(cursorsKilled=[ref], cursorsNotFound=[], cursorsAlive=[], cursorsUnknown=[]), None
        if command in ("insert", "update", "delete"):
            require(not state.live, "concurrent cursor writes not in this profile")
            if command in ("update", "delete"):
                result = crud_options.statements(state.data, request, state.catalog, rules)
                if result is not None:
                    return result, None
            if command == "delete":
                return writes.delete(state.data, request, rules, default), None
            bypass = request.pop("bypassDocumentValidation", False)
            require(type(bypass) is bool, "boolean bypass only")
            reject = state.catalog.constraint(state.data, rules, bypass)
            if command == "insert":
                result = writes.insert(state.data, request, rules, reject)
            else:
                result = writes.update(state.data, request, rules, reject, default)
            state.catalog.exists |= bool(state.data)
            return result, None
        rows = list(state.data.values())
        if command == "find":
            try:
                values = reads.select(rows, request, rules, state.catalog.indexes, state.record_ids, default)
            except ExpressionFailure as error:
                if str(error) == "modulus.zero":
                    require("project.value" in rules and error.code == (16610, 4848403),
                            "computed find projection with a zero divisor")
                    rules.add("find.mod_zero")
                    return OneOf(tuple(fail(option) for option in error.code)), None
                require(str(error) in ("project.descendant", "project.overlap"), "find projection collision")
                rules.add(str(error))
                return fail(error.code), None
            except sort_keys.ParallelArrays as error:
                rules.add(str(error))
                return OneOf((fail(2), fail(171))), None
            except schema.Invalid as error:
                rules.add(str(error))
                return fail(), None
            if values is None:
                return fail(), None
            rules.add("find.read")
            single = request.get("singleBatch", False)
            require(type(single) is bool, "singleBatch requires a boolean")
            if single:
                rules.add("find.single")
            if "batchSize" in request:
                rules.add("find.batch")
            size = nat(request.get("batchSize", 101))
            require(not state.record_ids or (len(values) < size and not state.live),
                    "record identity requires closed batches")
            limited = type(values) is list and 0 < request.get("limit", 0) == len(values)
            return self._batch(state, values, size, single, "firstBatch", rules, limited=limited)
        if command == "aggregate":
            required = ("aggregate", "pipeline", "cursor")
            fields(request, required, ["allowDiskUse", "hint", "comment", "maxTimeMS", "let", "collation"])
            opts = {key: v for key, v in request.items() if key not in required}
            if opts:
                aggregation.options(opts)
                rules.add("aggregate.options")
            fields(request["cursor"], [], ["batchSize"])
            if aggregation.prohibited_facet(request["pipeline"]):
                rules.add("facet.forbidden")
                return fail(), None
            if violation := joins.violation(request["pipeline"]):
                rules.add(violation)
                return fail(), None
            rules.add("aggregate.read")
            mode = collation.operation(request, default, rules)
            try:
                values = aggregation.pipeline(rows, request["pipeline"], rules, request.get("let"), mode,
                                              sources=sources, indexes=state.catalog.indexes)
            except sort_keys.ParallelArrays as error:
                rules.add(str(error))
                return OneOf((fail(2), fail(171))), None
            except (aggregation.buckets.InvalidBucket, aggregation.windows.InvalidWindow, ExpressionFailure) as error:
                rules.add(str(error))
                code = error.code if isinstance(error, ExpressionFailure) else None
                if type(code) is tuple:
                    return OneOf(tuple(fail(option) for option in code)), None
                return fail(code), None
            size = nat(request["cursor"].get("batchSize", 101))
            return self._batch(state, values, size, False, "firstBatch", rules)
        if command in ("count", "distinct"):
            rules.add("read." + command)
            if command == "count":
                fields(request, ["count", "query"], ["skip", "limit", "collation"])
            else:
                fields(request, ["distinct", "key"], ["query", "collation"])
            mode = collation.operation(request, default, rules)
            expression = expression_selector(rules, "read.expression")
            matches = collation.matcher(request.get("query", {}), rules, mode, expression=expression)
            rows = [row for row in rows if matches(row)]
            if command == "count":
                require(request["query"], "use a nonempty predicate for exact counts")
                count = max(0, len(rows) - nat(request.get("skip", 0)))
                limit = nat(request.get("limit", 0))
                return ok(n=Number(min(count, limit) if limit else count, True)), None
            return ok(values=Bag(query.distinct(rows, request["key"], mode, rules))), None
        require(False, f"unmodeled command {command}")

    def _unordered_page(self, state, members, size, rules, previous=None, old_handle=None):
        offset = 0 if previous is None else previous.offset + previous.size
        sampled = type(members) is Sample
        remaining = (members.count if sampled else len(members)) - offset
        require(size != remaining, "ambiguous exact batch boundary")
        prefix = "sample" if sampled else "indexes"
        label = previous.label if previous else f"{prefix}{state.handles + 1}"
        term = SamplePage if sampled else CatalogPage
        batch = term(label, members, offset, min(size, remaining))
        rules.add("sample.page" if sampled else "catalog.page")
        if sampled:
            rules.add("cursor.reply")
        if size < remaining:
            state.handles += 1
            handle = Ref(f"cursor{state.handles}")
            cursor_id = Bind(handle.name, Kind.LIVE_CURSOR)
            state.live[handle.name] = batch
            rules.add("cursor.open")
        else:
            handle, cursor_id = None, Long(0)
            if old_handle:
                state.closed.add(old_handle.name)
            # A second fully drained listing must have a fresh page label.
            if previous is None:
                state.handles += 1
            rules.add("cursor.end")
        field = "nextBatch" if previous else "firstBatch"
        ns = f"{self.database}.{self.collection}"
        return ok(cursor=Contains({"id": cursor_id, "ns": ns, field: batch})), handle

    def _batch(self, state, rows, size, single, field_name, rules, previous=None, *, limited=False):
        if type(rows) in (Bag, CarryRows, Sample, Scores):
            if type(rows) is Sample:
                maximum = len(rows.population) if rows.count is None else rows.count
                if rows.count is not None and size < rows.count:
                    require(not single, "fixed-size sample cursor")
                    return self._unordered_page(state, rows, size, rules)
            else:
                maximum = len(rows.members)
            require(size > maximum, "unordered result must fit one batch")
            rules.update(("cursor.reply", "cursor.end"))
            return ok(cursor=Contains({"id": Long(0), "ns": f"{self.database}.{self.collection}",
                                       field_name: rows})), None
        full_limit = limited and size == len(rows) and size > 0
        require(single or full_limit or size != len(rows), "ambiguous exact batch boundary")
        rules.add("cursor.reply")
        if not single and len(rows) > size:
            state.handles += 1
            handle = Ref(f"cursor{state.handles}")
            cursor_id = Bind(handle.name, Kind.LIVE_CURSOR)
            state.live[handle.name] = LimitedPage(rows[size:]) if limited else rows[size:]
            rules.add("cursor.open")
        else:
            handle = None
            cursor_id = Long(0)
            if previous is not None:
                state.closed.add(previous.name)
            rules.add("cursor.limit_exhaust" if full_limit and not single else "cursor.end")
        ns = f"{self.database}.{self.collection}"
        return ok(cursor=Contains({"id": cursor_id, "ns": ns, field_name: rows[:size]})), handle
