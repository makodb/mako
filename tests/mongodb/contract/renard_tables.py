"""Verify three dated number tables referenced by the bucketAuto histories.

Optional online audit of the external mathematical convention. The
server and driver declarations use their usual offline source manifest.
"""

from hashlib import sha256
from html.parser import HTMLParser
import re
from urllib.request import Request, urlopen

from mongo80 import renard_cases as cases


EARLIEST = 721221223
R40_DIGEST = "88a448fee1dbea93d7b78a850d7ac36a45e69106a2dd1b0f0e42a8acf9c35ff6"
TABLES = {
    EARLIEST: (cases.AUGUST_2024, "91242deb7a615523acace66d9b66e69675abaf86e1db08619526fa46ebb90213"),
    1240794561: (cases.AUGUST_2024, "91242deb7a615523acace66d9b66e69675abaf86e1db08619526fa46ebb90213"),
    1390497805: (cases.DECEMBER_2026, "44dc28efc291aecc3b7cccffb9ea6ddbcaa8a194772c3b1ce51a715232d7ef00"),
}


class Rows(HTMLParser):
    def __init__(self):
        super().__init__()
        self.rows = []
        self.row = self.cell = None

    def handle_starttag(self, tag, attrs):
        if tag == "tr":
            self.row = []
        elif tag in ("td", "th") and self.row is not None:
            self.cell = []

    def handle_data(self, text):
        if self.cell is not None:
            self.cell.append(text)

    def handle_endtag(self, tag):
        if tag in ("td", "th") and self.cell is not None and self.row is not None:
            self.row.append(" ".join("".join(self.cell).split()))
            self.cell = None
        elif tag == "tr" and self.row is not None:
            self.rows.append(self.row)
            self.row = self.cell = None


def fingerprint(values):
    return sha256(" ".join(map(str, values)).encode("ascii")).hexdigest()


def verify(revision, html):
    expected, digest = TABLES[revision]
    if not re.search(r'"wgRevisionId"\s*:\s*' + str(revision) + r'\b', html):
        raise ValueError("revision mismatch")
    rows = Rows()
    rows.feed(html)
    rows.close()
    index, = [i for i, row in enumerate(rows.rows) if row == ["R5", "R10", "R20", "R40", "R80 add'l"]]
    # The earlier columns may span several rows. R40 and the additions
    # each have one cell per row and occupy the final two positions.
    pairs = rows.rows[index + 1:index + 41]
    for col, target in ((-2, cases.SERIES["R40"]), (-1, expected)):
        cells = [row[col] for row in pairs if len(row) >= 2]
        if len(cells) != 40 or not all(re.fullmatch(r"[1-9]\.\d{2}", cell) for cell in cells):
            raise ValueError("incomplete decimal column")
        values = tuple(int(cell.replace(".", "")) for cell in cells)
        if values != target or fingerprint(values) != (digest if col == -1 else R40_DIGEST):
            raise ValueError("column mismatch")
    return digest


def source(revision):
    if type(revision) is not int or revision not in TABLES:
        raise ValueError("unregistered revision")
    name = "Preferred_number" if revision == EARLIEST else "Renard_series"
    return f"https://en.wikipedia.org/w/index.php?title={name}&oldid={revision}"


if __name__ == "__main__":
    for revision in TABLES:
        request = Request(source(revision), headers={"User-Agent": "MongoDBInterfaceTableAudit/1.0 (github.com/makodb/mako)"})
        with urlopen(request, timeout=30) as page:
            print(revision, verify(revision, page.read().decode("utf-8")))
