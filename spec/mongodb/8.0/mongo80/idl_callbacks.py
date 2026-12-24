"""Value checks supported by published examples for named IDL callbacks.

A check covers a particular input condition. It does not assert that
the command succeeds or that a server accepts every other spelling.
Unmodeled forms yield None and retain their separate audit count.
"""

from dataclasses import dataclass
from typing import Callable

from . import terms as t


@dataclass(frozen=True)
class Constraint:
    check: Callable[[object, dict], bool | None]
    evidence: tuple[str, ...]


def collection_name(value, scope):
    if type(value) is t.CollectionOf:
        # resolve() extracts the nonempty suffix only after checking
        # the bound namespace in the originating database.
        namespace = scope.get(value.namespace.name)
        if type(namespace) is t.NamespaceIn and namespace.database == value.database:
            return True
    if type(value) is str:
        if not value or "\x00" in value:
            return False
        if value in ("$cmd.listCollections", "$cmd.bulkWrite"):
            return True
        if (value.isascii() and (value[0].isalpha() or value[0] == "_")
                and all(ch.isalnum() or ch in "_-" for ch in value)):
            return True
    return None


GET_MORE = "query_request_helper::validateGetMoreCollectionName"
CALLBACKS = {
    GET_MORE: Constraint(collection_name, (
        "release/src/mongo/db/query/getmore_command.idl#L51-L54",
        "manual/reference/command/getMore.txt#L68-L83",
        "manual/reference/limits.txt#L555-L573",
        "manual/reference/command/listCollections.txt#L258-L265",
        "manual/reference/command/bulkWrite.txt#L505-L512",
    )),
}
