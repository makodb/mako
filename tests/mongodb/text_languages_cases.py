"""Text scores across languages, index versions, and nested or weighted fields."""
from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from text_indexes_cases import KEY, LANGUAGES, SHORT, TEXT, WILD
from text_query_cases import CASE, DIACRITIC, LANG, RANK, scored, seed

DB = "native_text_languages"
WORDS = {
    "danish": "hus huse husene arbejde arbejder løbe løber det en til og fra",
    "dutch": "fiets fietsen fietser lopen loopt lopend spel spelen de een en ik van",
    "english": "run running runs runner dogs dog skies sky jumped jump fly flies cafés coffee the a i and",
    "finnish": "talo talossa talot koira koirat koirien kirja kirjoja ja on ei joka",
    "french": "chats chat café cafés cafés école écoles élève élèves manger mange mangent le les et un une",
    "german": "haus häuser Häuser hausaufgabe Straße straße strasse laufen läuft der eine das und",
    "hungarian": "ház házak házban háznál kutya kutyák könyv könyvek az a és hogy",
    "italian": "cane cani gatti gatto ragazzo ragazzi parlare parlando la il una di che",
    "norwegian": "hund hunder hundene huset hus biler bil går gå en et og den",
    "portuguese": "gato gatos coração corações livro livros correndo correr o a uma de que",
    "romanian": "casă case casa caselor copii copil carte cărți cărților de în la și",
    "russian": "кошка кошки кошку кошек русский русского книги книга машины машина в и на не",
    "spanish": "niño niños niña árboles árbol café cafés libro libros correr corriendo el una las y de",
    "swedish": "bil bilar bilarna huset hus hund hundar flicka flickor en ett den och",
    "turkish": "ev evler evleri kitap kitaplar öğrenci öğrenciler I İ i ı İstanbul istanbul ve bir bu",
    "none": "I i İ ı The the running run runs á à A and cafés CAFE school schools",
}
FLAGS = [{}, {CASE: True}, {DIACRITIC: True}, {CASE: True, DIACRITIC: True}]


def word_list(lang):
    return list(dict.fromkeys(WORDS[lang].split()))


def language_setup():
    for lang in LANGUAGES:
        words = word_list(lang)
        docs = words + [WORDS[lang], WORDS[lang].upper(), words[:4], " ".join(words[1:5]), "café run running the"]
        rows = [{"_id": i, "title": value} for i, value in enumerate(docs)]
        yield from seed(f"words_{lang}", rows, {"default_language": lang})


def languages():
    for lang, code in zip(LANGUAGES, SHORT + ["none"], strict=True):
        name = f"words_{lang}"
        words = word_list(lang)
        for i, term in enumerate(words + [WORDS[lang], " ".join(words[:5]), " ".join(words[4:9])]):
            yield f"word-{lang}-{i}", scored(name, term), []
        for j, opts in enumerate([{LANG: code}, {LANG: code.upper()}, {LANG: lang}, {LANG: "none"},
                                  {LANG: "english"}, {LANG: "fr"}, {LANG: "zz"}, {LANG: ""}]):
            yield f"lang-{lang}-{j}", scored(name, WORDS[lang], opts, RANK), []
        for j, opts in enumerate(FLAGS):
            for i, term in enumerate([words[0], words[0].upper(), f'"{words[0]} {words[1]}"', WORDS[lang].upper()]):
                yield f"sensitive-{lang}-{i}-{j}", scored(name, term, opts), []


UNICODE = [
    "cafe", "café", "Cafe", "Café", "CAFÉ", "CAFE", "cafe\u0301", "cafés", "cafeteria", "école",
    "écoles", "ecole", "ECOLE", "École", "Café Restaurant", "cafe restaurant", "café café",
    "I", "i", "İ", "ı", "straße", "Straße", "STRASSE", "Strasse", "maße", "mañana", "manana",
    "ø", "æ", "Αθήνα", "αθηνα", "Москва", "МОСКВА", "ёлка", "елка", "カフェ", "カフエ", "かがガ",
    "中文", "中文测试", "中文 词语", "中文，词语", "東京", "🚀", "rocket🚀ship", "rocket🚀 ship",
    "abc-xyz", "abc_xyz", "abc.xyz", "abc'xyz", "abc’xyz", "abc:xyz", "abc xyz", "abc—xyz", "abc\u00a0xyz",
    "don't", "don’t", "don", "rock'n'roll", "rock", "john's", "John", "jumps", "jump", "Jumping", "JUMPS",
    "the", "the café", "The coffee", "the quick brown fox", "fox", "the the", "123", "1.25", "1,000.00",
    "z"*32, "z"*33, "z"*224, "z"*225, "z"*1000, "あ"*100, "あ"*100 + "b",
]
CHECK = ["café", "cafe", "CAFÉ", "Café", "cafe\u0301", "CAFE", '"café"', '"cafe restaurant"', "école", "ecole",
         "i", "I", "İ", "ı", "straße", "strasse", "manana", "mañana", "ø", "æ", "αθηνα", "москва", "елка",
         "カフェ", "中文", "词语", "東京", "rocket", "ship", "🚀", "abc", "xyz", "abc_xyz", "abc'xyz", "abc’xyz",
         '"abc xyz"', "don", "don't", "rock", "john", "john's", "the", "the quick", "jump", "jumps", "JUMPS",
         "1", "1.25", "123", *UNICODE[-7:]]


def versions_setup():
    for i, alias in enumerate(["english", "en", "eng", "English", "EN", "none", "es", "fr", "unknown"]):
        data = ["the", "jump", "jumped", "jumping", "rock'n'roll", "rock", "livres", "libros",
                "jump the café", "the jumped rock'n'roll", "The rock", "CAFÉ"]
        yield from seed(f"alias_{i}", [{"_id": n, "title": v} for n,v in enumerate(data)],
                        {"textIndexVersion": 1, "default_language": alias})
    for version in [1, 2, 3]:
        for lang in ["english", "none"]:
            name = f"version_{version}_{lang}"
            yield from seed(name, [{"_id": i, "title": value} for i, value in enumerate(UNICODE)],
                            {"textIndexVersion": version, "default_language": lang})


def versions():
    for i in range(9):
        for n, term in enumerate(["the", "jump", "jumping", "rock", "roll", "livres", "libro", "café"]):
            yield f"alias-{i}-{n}", scored(f"alias_{i}", term), []
        for j, lang in enumerate(["en", "eng", "English", "english", "es", "none"]):
            yield f"query-lang-{i}-{j}", scored(f"alias_{i}", "the jump rock", {LANG: lang}), []
    for version in [1, 2, 3]:
        for lang in ["english", "none"]:
            name = f"version_{version}_{lang}"
            for i, term in enumerate(CHECK):
                for j, opts in enumerate(FLAGS if i < 15 or term in ["jump", "abc", "JUMPS", "москва"] else [{}]):
                    yield f"unicode-{version}-{lang}-{i}-{j}", scored(name, term, opts), []
            for j, opts in enumerate([{LANG: s} for s in ["simple", "zz", "EN", "en", "english", "none", "fr"]]):
                yield f"other-{version}-{lang}-{j}", scored(name, "jump the café", opts), []


def fields():
    for name, opts in [
        ("single", {}), ("wild", {"key": {WILD: TEXT}}),
        ("weighted", {"key": {**KEY, "body": TEXT}, "weights": {"title": 7, "body": 3}}),
        ("wildweight", {"key": {WILD: TEXT}, "weights": {"title": 5, "item.title": 8}}),
        ("extra", {"weights": {"body": 2, "item.title": 4}}),
        ("overlap", {"key": {"item": TEXT, "item.title": TEXT}}),
        ("deep", {"key": {"item.title": TEXT, "nested.body": TEXT}}),
        ("override", {"key": {**KEY, "item.title": TEXT}, "language_override": "locale"}),
    ]:
        yield name, opts


def field_docs():
    title = ["red blue", "blue", ["blue", "blue", "sky"], ["blue", ["blue"]], ["sky", "blue"], "sky", "blue sky"]
    for i, value in enumerate(title):
        yield {"title": value, "body": title[(i+2) % len(title)], "item": {"title": title[(i+3) % len(title)]},
               "nested": [{"body": value}, {"body": "blue"}]}
    for item in ["blue", ["blue", "sky"], ["blue sky"], {"title": "blue"}, {"title": ["blue", "sky"]},
                 [{"title": "blue"}, {"title": "sky"}], {"sub": "blue"}, [["blue"]], [[{"title": "blue"}]],
                 {"title": "the running dogs", "language": "none"}, {"title": "the running dogs", "locale": "none"}]:
        yield {"item": item}
    for lang in ["en", "none", "fr", "es", "tr"]:
        yield {"language": lang, "title": "the running dogs café", "body": "run running", "item": {"title": "running"}}
        yield {"locale": lang, "title": "the running dogs café", "body": "run running", "item": {"language": "en", "title": "running"}}


def setup():
    yield "reset", [], {"dropDatabase": 1}
    yield from language_setup()
    yield from versions_setup()
    rows = [{"_id": i, **doc} for i, doc in enumerate(field_docs())]
    for name, opts in fields():
        yield from seed(name, rows, opts)


def cases():
    yield from languages()
    yield from versions()
    for name, _ in fields():
        for i, term in enumerate(["blue", "blue sky", '"blue sky"', "sky", "red", "blue -red", "the", "run",
                                  "running", "dogs", "dog", "cafe", "en", "none", "fr", "es", "tr"]):
            for j, opts in enumerate([{}, {LANG: "none"}, {LANG: "french"}]):
                yield f"fields-{name}-{i}-{j}", scored(name, term, opts, RANK), []


def capture(address, client):
    records = capture_commands(address, client, DB, setup())
    records += capture_pipeline(address, client, DB, [], cases())
    with client(address) as conn:
        conn.drop_database(DB)
    return records


def text_languages_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
