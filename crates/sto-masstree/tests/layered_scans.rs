#![cfg(mtree_native_integration)]

use masstree::{KeyBound, Runtime, RuntimeConfig, ScanDirection, ScanRequest};
use sto_masstree::rows::Rows;

#[test]
fn scans_keep_every_row_and_leaf_across_many_deep_key_prefixes() {
    for length in [129, 1024] {
        check_layered_scan(length);
    }
}

fn check_layered_scan(length: usize) {
    let runtime = Runtime::new(RuntimeConfig::new()).unwrap();
    let worker = runtime.attach().unwrap();
    let rows = Rows::new(&runtime, &worker, 256, 1 << 20).unwrap();
    let mut keys = Vec::new();
    for prefix in 0u64..64 {
        for suffix in [0, 2] {
            let mut key = prefix.to_be_bytes().to_vec();
            key.resize(length - 1, 0);
            key.push(suffix);
            rows.resolve(&worker, &key).unwrap();
            keys.push(key);
        }
    }
    for direction in [ScanDirection::Forward, ScanDirection::Reverse] {
        for capacity in [128, 1, 4, 32, 256] {
            let mut seen = Vec::new();
            let mut after: Option<Vec<u8>> = None;
            for _ in 0..=keys.len() {
                let mut request = ScanRequest::new(direction).with_entry_capacity(capacity);
                if let Some(key) = &after {
                    request = match direction {
                        ScanDirection::Forward => request.with_lower(KeyBound::Excluded(key)),
                        ScanDirection::Reverse => request.with_upper(KeyBound::Excluded(key)),
                    };
                }
                let chunk = rows.scan(&worker, request).unwrap_or_else(|error| {
                    panic!("direction {direction:?}, capacity {capacity}: {error:?}")
                });
                for observation in chunk.observations {
                    observation.leaf.check(observation.version).unwrap();
                }
                after = chunk.entries.last().map(|row| row.key().to_vec());
                seen.extend(chunk.entries.iter().map(|row| row.key().to_vec()));
                if chunk.end {
                    break;
                }
                assert!(after.is_some(), "a nonterminal chunk must make progress");
            }
            let mut expected = keys.clone();
            if direction == ScanDirection::Reverse {
                expected.reverse();
            }
            assert_eq!(
                seen, expected,
                "direction {direction:?}, capacity {capacity}"
            );
        }
    }
}
