"""Independent environment clauses of the Unified Test Format.

This projection considers only Atlas Serverless and CSFLE. It cannot
establish the full test prerequisites or prove that a test ran.
"""

from dataclasses import dataclass


def permits(flag, active):
    if type(active) is not bool or flag not in ("allow", "forbid", "require"):
        raise ValueError("invalid deployment condition")
    return flag == "allow" or (flag == "require") == active


@dataclass(frozen=True)
class Environment:
    serverless: bool = False
    server: tuple = (8, 0, 38)
    crypt: tuple | None = (1, 21, 3)
    shared: bool = False
    daemon: bool = False

    @property
    def supports_csfle(self):
        return (self.server >= (4, 2, 0) and self.crypt is not None and (self.shared or self.daemon))

    def csfle(self, required, minimum=None):
        if type(required) is not bool or not required and minimum is not None:
            raise ValueError("invalid CSFLE clause")
        if not required:
            return not self.supports_csfle
        return self.supports_csfle and (minimum is None or self.crypt >= minimum)

    def scope(self, alternatives, *, check_csfle=True):
        """Accept one branch as a whole. Never mix predicates from distinct branches."""
        if not alternatives:
            raise ValueError("empty runOnRequirements")
        accepted = False
        for deployment, required, minimum in alternatives:
            serverless_ok = permits(deployment, self.serverless)
            csfle_ok = required is None or self.csfle(required, minimum)
            accepted |= serverless_ok and (csfle_ok or not check_csfle)
        return accepted

    def accepts(self, file, test, *, check_csfle=True):
        outer = self.scope(file, check_csfle=check_csfle)
        inner = self.scope(test, check_csfle=check_csfle)
        return outer and inner
