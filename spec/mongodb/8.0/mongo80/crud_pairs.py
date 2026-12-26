"""Matched driver inputs for the finite CRUD operations and options."""

from dataclasses import dataclass, replace

from . import crud_surface, stable_client
from .terms import require

SUITE = "crud-arguments"
PREFIX = "arg_"


@dataclass(frozen=True)
class Pair:
    key: str
    field: str
    value: object
    base: dict
    compiler: object
    rule: str
    rejected: bool = False

    @property
    def stem(self):
        return PREFIX + self.key.replace(".", "_") + "_" + self.field

    def histories(self, table):
        require(self.key in table and self.field not in self.base, "one separate option")
        binding = table[self.key]
        require(any(f["name"] == self.field and (f["state"] == crud_surface.REJECT) == self.rejected
                    for f in binding["options"]), "declared option position")
        symbols = {c["name"] for c in binding["c"]}
        for present in (False, True):
            name = self.stem + ("_set" if present else "_omit")
            args = {**self.base, **({self.field: self.value} if present else {})}
            selected = crud_surface.operation(table, binding["receiver"], binding["operation"], args,
                                              rejecting=self.field if self.rejected and present else None)
            require(selected[0][0] == self.key and (self.field in selected[0][1]) == present, "option selection")
            plan, index = self.compiler(name, binding, args)
            call = plan.steps[index]
            require(plan.name == "driver-" + name and call.request["api"] in symbols, "bound C function")
            require(call.command and call.expect.fields["events"], "a monitored application command")
            require(self.rule not in call.rules, "one attachment per target")
            call = replace(call, rules=(*call.rules, self.rule))
            yield replace(plan, steps=(*plan.steps[:index], call, *plan.steps[index+1:]))


def selections():
    from . import crud_aggregate, crud_counts, crud_find, crud_writes
    yield from crud_find.pairs()
    yield from crud_counts.pairs()
    yield from crud_aggregate.pairs()
    yield from crud_writes.pairs()


def programs(table):
    pairs = list(selections())
    require(len(set(p.stem for p in pairs)) == len(pairs), "unique argument contrast")
    return list(stable_client.ordinary(plan for p in pairs for plan in p.histories(table)))


def summary(table, plans):
    """Validate the exact plan and rule positions before counting an option."""
    result = {key: [] for key in table}
    scheduled = {p.name: p for p in plans}
    for p in selections():
        for plan in stable_client.ordinary(p.histories(table)):
            require(scheduled.pop(plan.name, None) == plan, "changed CRUD contrast " + plan.name)
        result[p.key].append(p.field)
    require(not scheduled and len(plans) == sum(map(len, result.values())) * 2, "excess CRUD contrasts")
    return result
