use super::*;

fn check_selection(fixtures: &str, expected_count: usize) {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path()).unwrap();
    let mut worker = store.attach_worker().unwrap();
    let mut count = 0;
    for (number, line) in fixtures.lines().enumerate() {
        let bytes: Vec<_> = line
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        let fixture = crate::codec::decode(&bytes).unwrap();
        let collection = format!("rows_{number}");
        store
            .transaction(&mut worker, |tx| {
                for value in fixture.get_array("documents").unwrap() {
                    tx.insert("selection", &collection, value.as_document().unwrap())?;
                }
                Ok(())
            })
            .unwrap();
        let spec = crate::index_spec::normalize(fixture.get_document("spec").unwrap()).unwrap();
        store
            .create_indexes(&mut worker, "selection", &collection, &[spec])
            .unwrap();
        let query = Query::parse(fixture.get_document("query").unwrap()).unwrap();
        let selected = store
            .read_transaction(&mut worker, |tx| {
                let index = if let Ok(pattern) = fixture.get_document("sort") {
                    let sort = crate::sort::Sort::parse(pattern)?.unwrap();
                    tx.automatic_sort_index(
                        "selection",
                        &collection,
                        &query,
                        &sort,
                        false,
                        &Default::default(),
                    )?
                } else {
                    tx.automatic_read_index(
                        "selection",
                        &collection,
                        &query,
                        false,
                        &Default::default(),
                    )?
                };
                if let Ok(expected) = fixture.get_i32("trial_candidates") {
                    let plans = query.secondary_read_trial_plans(index.as_ref().unwrap())?;
                    assert_eq!(
                        plans.as_ref().map_or(1, Vec::len),
                        expected as usize,
                        "case {:?}",
                        fixture.get_array("case").unwrap()
                    );
                }
                Ok(index.is_some())
            })
            .unwrap();
        assert_eq!(
            selected,
            fixture.get_bool("selected").unwrap(),
            "case {:?}",
            fixture.get_array("case").unwrap()
        );
        count += 1;
    }
    assert_eq!(count, expected_count);
}

#[test]
fn automatic_unsorted_index_selection_matches_reference() {
    check_selection(
        include_str!("../../tests/fixtures/index_partial_unsorted_plans.hex"),
        80,
    );
}

#[test]
fn automatic_unsorted_multikey_trials_match_reference() {
    check_selection(
        include_str!("../../tests/fixtures/index_partial_unsorted_trial_plans.hex"),
        48,
    );
}

#[test]
fn automatic_unsorted_secondary_multikey_trials_match_reference() {
    check_selection(
        include_str!("../../tests/fixtures/index_secondary_unsorted_trial_plans.hex"),
        32,
    );
}

#[test]
fn automatic_sorted_secondary_multikey_trials_match_reference() {
    check_selection(
        include_str!("../../tests/fixtures/index_secondary_sorted_trial_plans.hex"),
        32,
    );
}
