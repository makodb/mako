"""Regenerate observed text-search stop words from an ISO candidate list.

Use a disposable MongoDB 8.0.38 server with an empty database. The input is
src/iso/stopwords-iso.json from stop-words 0.10.1. The generated output
contains only individual words that produced no indexed query terms.
"""
import json
from pathlib import Path

from text_indexes_cases import LANGUAGES, SHORT


def observe(db, candidates):
    collection = db.create_collection("stop_word_probe")
    try:
        collection.create_index([("value", "text")])
        groups = []
        for lang, code in zip(LANGUAGES[:-1], SHORT, strict=True):
            words = set(candidates.get(code, []))
            if code == "nb":
                words.update(candidates.get("no", []))
            skipped = []
            for word in sorted(set(v.lower() for v in words)):
                if not word.isalpha() and not (code == "en" and word.replace("'", "").isalpha()):
                    continue
                filt = {"$text": {"$search": word, "$language": lang}}
                reply = db.command({"explain": {"find": collection.name, "filter": filt},
                                    "verbosity": "queryPlanner"})
                plan = reply["queryPlanner"]["winningPlan"]
                if not plan["parsedTextQuery"]["terms"]:
                    skipped.append(word)
            groups.append(lang + " " + " ".join(skipped))
        return "\n".join(groups) + "\n"
    finally:
        collection.drop()


def generate(db, path, output):
    assert db.client.server_info()["version"] == "8.0.38"
    data = observe(db, json.loads(Path(path).read_text(encoding="utf-8")))
    Path(output).write_text(data, encoding="utf-8")
