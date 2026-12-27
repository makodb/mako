"""Mark positions left unexamined after an interrupted reference history."""


def unexamined(plans, failures, count):
    """A terminal failure withholds the remainder of that history, even on retry success."""
    if not count:
        return []
    index = {p.name: p for p in plans}
    result = []
    for failure in failures:
        if failure.get("continued") or failure.get("terminalReview") or failure["step"] == 0:
            continue
        plan = index[failure["history"]]
        for n, step in enumerate(plan.steps[failure["step"]:], failure["step"] + 1):
            result.append({"history": plan.name, "step": n, "profile": plan.profile, "command": step.command})
    if len(result) != count:
        raise ValueError("unexamined steps disagree with the frozen schedule")
    return result


def withheld_reviews(plans, failures, registry):
    """A stopped step itself can also lack the independent comparison."""
    index = {p.name: p for p in plans}
    reviews = []
    for failure in failures:
        if failure.get("continued") or failure.get("terminalReview") or failure["step"] == 0:
            continue
        plan = index[failure["history"]]
        start = failure["step"]
        for n, step in enumerate(plan.steps[start - 1:], start):
            review = getattr(step, "review", None)
            if review and (anchor := registry[review.rule].get("publishedAgainst")):
                reviews.append({"history": plan.name, "step": n, "rule": review.rule, "against": anchor})
    return {"uncheckedComparisons": reviews} if reviews else {}
