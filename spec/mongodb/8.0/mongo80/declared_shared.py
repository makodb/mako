"""One malformed private argument on the same endpoint as its typed control."""

from dataclasses import replace

from .declared_catalog import rejected
from .terms import SourceReview, require, same_pattern


METADATA = "declaration.common_fields"
VERSION = "declaration.placement_fields"
PARTICIPANT = "declaration.participant_fields"
READS = ("$configServerState", "tracking_info", "expectPrefix", "mayBypassWriteBlocking",
         "maxTimeMSOpOnly", "allowImplicitCollectionCreation")


def before(plan, rule, *paths, command=None):
    require(bool(paths), "designated field")
    for index, step in enumerate(plan.steps):
        if command is not None and step.command != command:
            continue
        if all(path.split(".")[0].removesuffix("[]") in step.request for path in paths):
            errors = tuple(replace(rejected(step, path, rule), on_member=step.on_member) for path in paths)
            if rule == METADATA:
                # The non-strict common argument object does not impose
                # the generic shape on these fields. Test exact rows only.
                from .request_metadata import reading
                _, expected = reading(step.request["$db"])
                probe = SourceReview("declaration.common_read", expected)
                errors = tuple(replace(bad, review=probe) for bad in errors)
            return replace(plan, steps=(*plan.steps[:index], *errors, *plan.steps[index:]))
    raise ValueError(f"no typed control for {plan.name} {paths}")


def independent(plan, index):
    """Only the malformed step is dispensable. The typed control still runs."""
    from . import participant_options, placement_versions, request_metadata, shared_arguments
    step = plan.steps[index - 1]
    groups = {METADATA: (shared_arguments, request_metadata), VERSION: (placement_versions,),
              PARTICIPANT: (participant_options,)}
    for rule in groups:
        if rule in step.rules:
            return any(p.name == plan.name and same_pattern(plan, p)
                       for module in groups[rule] for p in module.histories())
    return False
