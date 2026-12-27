"""Paired comparisons with the same rows, ordering and predicates on the wire and via C."""

from dataclasses import dataclass

from . import collated_reads, linguistic


SUITE = "linguistic-collation"


@dataclass(frozen=True)
class Sample:
    name: str
    words: tuple
    modes: tuple
    target: str

    def rows(self):
        return [{"_id": i, "label": value} for i, value in enumerate(self.words, 1)]

    def selections(self):
        for mode in self.modes:
            for selector in ({}, {"label": self.target}, {"label": {"$lt": self.target}}):
                yield selector, mode


def samples():
    yield Sample("german", ("öf", "of"), linguistic.GERMAN, "of")
    yield Sample("diacritics", ("áa", "aá", "áá", "aa"), linguistic.BACKWARDS, "aá")
    yield Sample("composed", ("a\u0301", "Á", "a", "A\u0301", "á", "A"), linguistic.NORMAL, "á")
    for strength in (1, 2, 3):
        modes = tuple(p for p in linguistic.CASE if p["strength"] == strength)
        yield Sample("case_" + str(strength), ("Á", "a", "á", "A"), modes, "A")
    for name, pair in (("hyphen", ("ab", "a-b")), ("space", ("ab", "a b"))):
        for strength in (1, 3, 4, 5):
            modes = tuple(p for p in linguistic.VARIABLE if p["strength"] == strength)
            yield Sample(name + "_" + str(strength), pair, modes, "ab")


def histories(*, driver):
    for case in samples():
        name = "linguistic_" + case.name
        if driver:
            yield collated_reads.client(case, name, "client.locale_reads")
        else:
            yield collated_reads.wire(case, name)
