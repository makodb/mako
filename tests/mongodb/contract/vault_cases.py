"""Cross-check the public ClientEncryption example against the C release."""

from base64 import b64decode
import re

SOURCE = "drivers/client-side-encryption/tests/README.md"
C_TEST = "libmongoc/src/libmongoc/tests/test-mongoc-client-side-encryption.c"


def fixtures(docs, root):
    text = docs[SOURCE]
    before = text[:text.index("### 2. Data Key and Double Encryption")]
    start = before.index("## Prose Tests")
    section = before[start:]
    master, material, expected = re.findall(r"```text\n\s*([A-Za-z0-9+/=]+)\s*```", section)
    replacement, = re.findall(r"UUID with base64 value `([^\n`]+)`", section)
    c = (root / C_TEST.removeprefix("libmongoc/")).read_text()
    block = c[c.index("test_create_datakey_with_custom_key_material("):c.index("test_datakey_and_double_encryption(void")]
    joined = re.sub(r'"\s*"', '', block)
    if (material not in joined or expected not in joined or b64decode(replacement, validate=True) != bytes(16)
            or len(b64decode(master, validate=True)) != 96 or len(b64decode(material, validate=True)) != 96):
        raise ValueError("review ClientEncryption example")
    return [{"source": SOURCE, "first": before[:start].count("\n") + 1, "last": len(before.splitlines()),
             "master": master, "material": material, "replacement": replacement, "expected": expected}]


# Every limitation describes what remains to be observed in the cited section.
# A link to a history identifies a prediction, never a passing verdict.
LIMITS = {
    2: "Local explicit encryption and automatic decryption only. Query analysis and the other providers remain open.",
    3: "Needs an external vault client, authentication failure and automatic query analysis.",
    4: "Requires automatic analysis of local schema fixtures near the message and document size limits.",
    5: "Requires automatic analysis on a view.",
    6: "Requires the multi-provider corpus and automatic analysis.",
    7: "Requires provider endpoints and credentials.",
    8: "Separate spawn and handshake observations for shared library, explicit bypass and query analysis options.",
    9: "Requires the prescribed pool limits, client counts and command sequences.",
    10: "Requires a controlled TLS fixture for certificate and hostname errors.",
    11: "Requires the test KMS servers and TLS client certificates.",
    14: "Observe aggregate replies with automatic encryption bypassed. Automatic query analysis remains untested.",
    15: "Requires an authorized AWS environment.",
    16: "Only local to local and the missing provider case. Other provider pairs remain untested.",
    17: "Requires a controlled metadata environment and GCP integration.",
    18: "Requires the separate local IMDS simulator. No Azure account needed for this section.",
    19: "Requires an authorized Azure environment.",
    20: "Requires a loaded crypt_shared library.",
    21: "All four local cases. The AWS cases remain untested.",
    24: "Requires a KMS test endpoint with independent network and HTTP failures.",
    25: "Requires query analysis for joins using encrypted schemas.",
    26: "Requires AWS provider callbacks and provider integration.",
    27: "Requires MongoDB 8.2 or later, outside the 8.0 server profile.",
    28: "Requires real AWS credentials and a KMS proxy.",
}


def links(examples, inputs):
    from mongo80 import decrypt_events, qe_prose, qe_prose_creation, qe_prose_equality, vault_prose
    custom, create, assign, rotate, missing, ranges = vault_prose.histories(examples)
    return {1: [custom], 2: [vault_prose.application(vault_prose.fixture(examples))],
            12: qe_prose_equality.histories(inputs), 13: [create, assign],
            14: decrypt_events.histories(examples), 16: [rotate, missing],
            21: qe_prose_creation.histories(inputs), 22: qe_prose.histories(inputs), 23: [ranges]}


def numbered(docs, examples, inputs):
    lines = docs[SOURCE].splitlines()
    cases = links(examples, inputs)
    headings = [(i, h) for i, line in enumerate(lines) if (h := re.fullmatch(r"### (\d+)\. (.*)", line))]
    if len(headings) != 28:
        raise ValueError("review encryption section count")
    rows = []
    seen = set()
    for index, (start, heading) in enumerate(headings, 1):
        if int(heading[1]) != index:
            raise ValueError("review encryption prose numbering")
        stop = headings[index][0] if index < len(headings) else len(lines)
        subheads = [{"first": n + 1, "heading": lines[n][5:]} for n in range(start + 1, stop)
                    if lines[n].startswith("#### ")]
        names = [p.name for p in cases.get(index, ())]
        if not names and index not in LIMITS or set(names) & seen or len(names) != len(set(names)):
            raise ValueError("missing or repeated encryption section witness")
        seen.update(names)
        if index == 27 and "8.2.0+" not in "\n".join(lines[start:stop]):
            raise ValueError("review minimum version for encrypted strings")
        rows.append({"source": SOURCE, "case": index, "first": start + 1, "last": stop,
                     "heading": heading[2], "sections": subheads, "histories": names,
                     "limitation": LIMITS.get(index)})
    return rows
