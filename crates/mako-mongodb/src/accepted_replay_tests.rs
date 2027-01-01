//! Deliberate differences from MongoDB 8.0.38, decided 2027-01-01.
//! Each fixture is used by exactly its two <fixture>_reference_{in_memory,on_mako}
//! tests. Lines are one-based, array indices zero-based. Rule names refer to
//! spec/mongodb/8.0/rules.json and reviews.json. Values run from recording to Mako.
use super::*;
use crate::codec::encode;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Differences(BTreeMap<usize, (String, Vec<Change>)>);

enum Change {
    Field(&'static str, Bson, Bson),
    Slice(&'static str, usize, Vec<Bson>, Vec<Bson>),
}

fn field(path: &'static str, recorded: impl Into<Bson>, mako: impl Into<Bson>) -> Change {
    Change::Field(path, recorded.into(), mako.into())
}

impl Differences {
    pub(super) fn for_fixture(name: &str) -> Self {
        use Change::Slice;
        let mut list = Self::default();
        let mut add = |line, case: &str, changes| {
            assert!(list.0.insert(line, (case.to_owned(), changes)).is_none());
        };
        match name {
            // gaps.occupied, stage.densify. Emit the missing minimum before the first
            // real row. All batch changes below follow from dropping one generated row.
            DENSIFY => {
                let input = |p: i32, t: i32| Bson::Document(doc! {"p":p,"t":t,"x":1});
                let gap = |p: i32, t: i32| Bson::Document(doc! {"p":p,"t":t});
                add(
                    654,
                    "shared-1-0",
                    vec![
                        Slice(
                            "rows",
                            1,
                            vec![
                                input(1, 3),
                                gap(0, 3),
                                gap(0, 5),
                                input(0, 6),
                                gap(1, 1),
                                gap(1, 3),
                            ],
                            vec![gap(1, 1), input(1, 3), gap(0, 3), gap(0, 5), input(0, 6)],
                        ),
                        field("batches.4", 1, 0),
                    ],
                );
                for (line, case) in [(660, "shared-3-0"), (675, "shared-8-0")] {
                    add(
                        line,
                        case,
                        vec![
                            Slice(
                                "rows",
                                1,
                                vec![input(1, 3), gap(1, 1), gap(1, 3)],
                                vec![gap(1, 1), input(1, 3)],
                            ),
                            Slice("batches", 4, vec![2.into(), 0.into()], vec![1.into()]),
                        ],
                    );
                }
                // Off-grid first input: only the order changes, with no final $sort.
                add(
                    669,
                    "shared-6-0",
                    vec![Slice(
                        "rows",
                        1,
                        vec![input(1, 2), gap(0, 3), gap(0, 5), input(0, 6), gap(1, 1)],
                        vec![gap(1, 1), input(1, 2), gap(0, 3), gap(0, 5), input(0, 6)],
                    )],
                );
                add(
                    672,
                    "shared-7-0",
                    vec![Slice(
                        "rows",
                        1,
                        vec![input(1, 2), gap(1, 1)],
                        vec![gap(1, 1), input(1, 2)],
                    )],
                );
                let duplicate = || vec![Bson::Document(doc! {"p":"c","t":2})];
                for (line, case) in [
                    (693, "store-0-1"),
                    (694, "strict-0-1"),
                    (705, "partition-0-0"),
                    (706, "partition-0-1"),
                ] {
                    add(
                        line,
                        case,
                        vec![
                            Slice("rows", 13, duplicate(), vec![]),
                            field("batches.10", 1, 0),
                        ],
                    );
                }
                add(
                    695,
                    "facet-0-1",
                    vec![Slice("rows.0.grids", 13, duplicate(), vec![])],
                );
                add(
                    709,
                    "partition-0-4",
                    vec![
                        Slice("rows", 9, vec![doc! {"_id":6,"t":2}.into()], vec![]),
                        field("batches.19", 1, 0),
                    ],
                );
            }
            // gaps.occupied. Count the same grid as execution in all four plans.
            EXPLAIN_DENSIFY => {
                for (plan, first) in [
                    ("plain", 791_usize),
                    ("indexed", 1175),
                    ("keyed", 1559),
                    ("mixed", 1943),
                ] {
                    let mut stats = |offset: usize, case: &str, changes| {
                        add(first + offset, &format!("{plan}-{case}"), changes);
                    };
                    let grid = || field("stages.1.nReturned", 52_i64, 51_i64);
                    stats(0, "source-1-0-execution", vec![grid()]);
                    stats(4, "source-1-2-execution", vec![grid()]);
                    stats(5, "source-1-2-allPlansExecution", vec![grid()]);
                    stats(
                        6,
                        "source-1-3-execution",
                        vec![field("stages.2.nReturned", 10_i64, 9_i64)],
                    );
                    stats(
                        8,
                        "source-1-4-execution",
                        vec![field("stages.3.nReturned", 52_i64, 51_i64)],
                    );
                    // Emitting the missing minimum early satisfies $limit:3 after two inputs.
                    stats(
                        12,
                        "after-1-0-execution",
                        vec![field("stages.0.nReturned", 3_i64, 2_i64)],
                    );
                    stats(16, "after-1-2-execution", vec![grid()]);
                    stats(17, "after-1-2-allPlansExecution", vec![grid()]);
                    // The following $set passes through exactly the rows from $densify.
                    stats(
                        18,
                        "after-1-3-execution",
                        vec![grid(), field("stages.2.nReturned", 52_i64, 51_i64)],
                    );
                    stats(20, "after-1-4-execution", vec![grid()]);
                }
            }
            SAMPLE => {
                let invalid = doc! {"ok":0.0,"code":28746,"codeName":"Location28746",
                "errmsg":"size argument to $sample must be an integer","batches":[],"rows":[]};
                let negative = doc! {"ok":0.0,"code":28747,"codeName":"Location28747",
                "errmsg":"size argument to $sample must not be negative","batches":[],"rows":[]};
                let mut reject = |line, case: &str, reply: Document| {
                    add(line, case, vec![field("", reply, invalid.clone())]);
                };
                // Each $count runs with first batch size 0, 1 and 101 respectively.
                let mut count = |first: usize, id: usize, n: i32| {
                    let batches = if n == 0 {
                        [vec![0, 0], vec![0], vec![0]]
                    } else {
                        [vec![0, 1], vec![1, 0], vec![1]]
                    };
                    for (offset, batch) in batches.into_iter().enumerate() {
                        let size = [0, 1, 101][offset];
                        let rows = if n == 0 { vec![] } else { vec![doc! {"n":n}] };
                        reject(
                            first + offset,
                            &format!("count-{id}-{size}"),
                            doc! {"ok":1.0,"batches":batch,"rows":rows},
                        );
                    }
                };
                // sample.fraction: require whole draws before checking sign. No truncation
                // of doubles or rounding of decimals, including negative fractions.
                count(17, 0, 0); // -0.1
                count(23, 2, 0); // 0.9
                count(29, 4, 1); // 1.9
                count(44, 9, 3); // Decimal128 2.8
                count(47, 10, 2); // Decimal128 2.5

                // Nonfinite: NaN and infinities cannot denote integer sizes (sample.fraction).
                count(50, 11, 0); // NaN
                count(53, 12, 7); // +infinity

                // Overflow: extend sample.fraction to signed 64-bit counts. 1e40 cannot
                // be represented. sample.oversize still applies to representable draws.
                count(56, 13, 7);
                reject(15, "invalid-14", negative.clone()); // fraction -1.2
                reject(16, "invalid-15", negative); // nonfinite -infinity
            }
            // calendar.unsigned. Only the two high-bit ObjectId dates shift by 2^32 seconds.
            TIMESERIES_MEASUREMENTS => {
                let date = bson::DateTime::from_millis;
                add(
                    285,
                    "dates-0-aggregate-0",
                    vec![
                        field("rows.1.oid", date(-31_536_000_000), date(4_263_431_296_000)),
                        field("rows.4.oid", date(-3_220_096_000), date(4_291_747_200_000)),
                    ],
                );
            }
            // quantile.maximum, quantile.special. p=1 includes a lone -infinity.
            WINDOW_STATISTICS => {
                let max = |path, value: f64| field(path, f64::MIN_POSITIVE, value);
                add(
                    96,
                    "series-1-5",
                    vec![
                        max("rows.0.quantiles.0", f64::NEG_INFINITY),
                        max("rows.1.quantiles.0", -3.0),
                        max("rows.2.quantiles.0", 0.0),
                    ],
                );
                add(
                    171,
                    "series-5-5",
                    vec![
                        max("rows.1.quantiles.0", f64::NEG_INFINITY),
                        max("rows.2.quantiles.0", -3.0),
                        max("rows.3.quantiles.0", 0.0),
                    ],
                );
                add(
                    265,
                    "series-10-5",
                    vec![
                        max("rows.0.quantiles.0", -3.0),
                        max("rows.1.quantiles.0", 0.0),
                    ],
                );
            }
            // inspect.standalone, inspect.background. A permitted scan looks up its
            // namespace, so an absent collection gets 26 before any index checks.
            VALIDATE => {
                let unsupported = doc! {"ok":0.0,
                "errmsg":"Running the validate command with { background: true } is not supported in standalone mode",
                "code":115,"codeName":"CommandNotSupported"};
                for (line, case, name) in [
                    (32, "target-7-2", "a.b"),
                    (40, "target-9-2", "$field"),
                    (48, "target-11-2", &"x".repeat(260)),
                    (60, "target-14-2", "valid"),
                    (62, "flag-background-0", "unknown"),
                    (66, "flag-background-4", "unknown"),
                    (67, "flag-background-5", "unknown"),
                    (68, "flag-background-6", "unknown"),
                    (69, "flag-background-7", "unknown"),
                    (70, "flag-background-8", "unknown"),
                    (126, "conflict-2-4", "unknown"),
                ] {
                    let missing = doc! {"ok":0.0,
                    "errmsg":format!("Collection 'validate_documents_probe.{name}' does not exist to validate."),
                    "code":26,"codeName":"NamespaceNotFound"};
                    add(line, case, vec![field("", unsupported.clone(), missing)]);
                }
                // observe() verifies the live catalog UUID before normalizing it.
                let scan = doc! {
                    "ns":"validate_documents_probe.rows","uuid":bson::Uuid::from_bytes([0;16]),
                    "nInvalidDocuments":0,"nNonCompliantDocuments":0,"nrecords":5,"nIndexes":7,
                    "keysPerIndex":{"_id_":5,"compound":9,"hashed":5,"optional":3,"part":2,"unique":5,"values":9},
                    "indexDetails":{"_id_":{"valid":true},"compound":{"valid":true},"hashed":{"valid":true},
                        "optional":{"valid":true},"part":{"valid":true},"unique":{"valid":true},"values":{"valid":true}},
                    "valid":true,"repaired":false,"warnings":[],"errors":[],"extraIndexEntries":[],
                    "missingIndexEntries":[],"corruptRecords":[],"ok":1.0
                };
                add(227, "indexed-14", vec![field("", unsupported, scan)]);
            }
            _ => {}
        }
        list
    }

    pub(super) fn matches(
        &mut self,
        line: usize,
        case: &str,
        recorded: &Document,
        actual: &[u8],
    ) -> bool {
        if encode(recorded).unwrap() == actual {
            return true; // Leave any now-unnecessary entry for unused() to report.
        }
        let Some((name, changes)) = self.0.remove(&line) else {
            return false;
        };
        assert_eq!(case, name, "wrong case on fixture line {line}");
        let mut expected = Bson::Document(recorded.clone());
        for change in changes {
            change.apply(&mut expected, case);
        }
        encode(expected.as_document().unwrap()).unwrap() == actual
    }

    pub(super) fn unused(&self) -> Option<String> {
        (!self.0.is_empty())
            .then(|| format!("unused accepted differences on lines {:?}", self.0.keys()))
    }
}

impl Change {
    fn apply(self, root: &mut Bson, case: &str) {
        let (Self::Field(path, ..) | Self::Slice(path, ..)) = self;
        let mut target = root;
        // An empty path means the complete reply, e.g. success vs error.
        for key in path.split_terminator('.') {
            target = match target {
                Bson::Array(a) => &mut a[key.parse::<usize>().unwrap()],
                Bson::Document(d) => d.get_mut(key).unwrap(),
                _ => panic!("{case}: missing {path}"),
            };
        }
        let (original, recorded, mako) = match self {
            Self::Field(_, old, new) => (std::mem::replace(target, new.clone()), old, new),
            Self::Slice(_, start, old, new) => {
                let slice = target
                    .as_array_mut()
                    .unwrap()
                    .splice(start..start + old.len(), new.clone());
                (
                    Bson::Array(slice.collect()),
                    Bson::Array(old),
                    Bson::Array(new),
                )
            }
        };
        // BSON equality alone can lose field order or the sign of a double zero.
        let bytes = |v| encode(&doc! {"value":v}).unwrap();
        let before = bytes(recorded);
        assert_eq!(
            bytes(original),
            before,
            "{case}: changed recording at {path}"
        );
        assert_ne!(before, bytes(mako), "{case}: redundant change at {path}");
    }
}

// Exercise the real two-field entry, including an unchanged neighboring field.
fn dates(first: i64, second: i64) -> Document {
    let date = bson::DateTime::from_millis;
    doc! {"ok":1.0, "rows":[{},{"oid":date(first)},{},{},{"oid":date(second)}]}
}

#[test]
fn wrong_mako_value_fails() {
    let recorded = dates(-31_536_000_000, -3_220_096_000);
    let wrong = dates(4_263_431_296_001, 4_291_747_200_000);
    assert!(!Differences::for_fixture(TIMESERIES_MEASUREMENTS).matches(
        285,
        "dates-0-aggregate-0",
        &recorded,
        &encode(&wrong).unwrap()
    ));
}

#[test]
fn unlisted_difference_fails_even_on_an_accepted_row() {
    let recorded = dates(-31_536_000_000, -3_220_096_000);
    let mut actual = dates(4_263_431_296_000, 4_291_747_200_000);
    let check = |line, result: &Document| {
        Differences::for_fixture(TIMESERIES_MEASUREMENTS).matches(
            line,
            "dates-0-aggregate-0",
            &recorded,
            &encode(result).unwrap(),
        )
    };
    assert!(check(285, &actual));
    assert!(!check(286, &actual));
    actual.insert("ok", 1_i32);
    assert!(!check(285, &actual));
}

#[test]
fn stale_entry_fails_when_the_recording_matches() {
    let recorded = dates(-31_536_000_000, -3_220_096_000);
    let mut list = Differences::for_fixture(TIMESERIES_MEASUREMENTS);
    assert!(list.matches(
        285,
        "dates-0-aggregate-0",
        &recorded,
        &encode(&recorded).unwrap()
    ));
    assert!(list.unused().unwrap().contains("285"));
}
