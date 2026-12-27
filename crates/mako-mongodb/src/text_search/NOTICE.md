# Native text index data

The Unicode 8.0.0 Character Database supplies the delimiter, diacritic,
decomposition and simple case-folding tables. See LICENSE-UNICODE.
`tests/mongodb/text_unicode.py` checks the SHA-256 digests of the inputs
and regenerates `unicode8.rs` from the following files.

- [PropList.txt](https://www.unicode.org/Public/8.0.0/ucd/PropList.txt)
- [CaseFolding.txt](https://www.unicode.org/Public/8.0.0/ucd/CaseFolding.txt)
- [UnicodeData.txt](https://www.unicode.org/Public/8.0.0/ucd/UnicodeData.txt)

`stopwords.txt` records individual words for which the MongoDB 8.0.38
standalone text query planner emitted no positive terms. The 15 language
lists are limited to the tested vocabulary. The input candidates come from
[Stopwords ISO](https://github.com/stopwords-iso/stopwords-iso) as packaged
in [stop-words 0.10.1](https://crates.io/crates/stop-words/0.10.1).
See LICENSE-STOPWORDS-ISO and LICENSE-STOP-WORDS.

To regenerate the lists in the test container, pass a disposable database
handle, the path to `src/iso/stopwords-iso.json` in that crate, and the
output path to `text_stopwords.generate` in `tests/mongodb`. The input
SHA-256 is `337af4d57d5fa1fecc2ffcae532e9b9f05db51c74ff18d3dde9572185a3cdae4`.
The output SHA-256 is `5fea19156245d4d011dfd51b3d35cd365fed3cbf79ff1c77ee7fba95f260e738`.
