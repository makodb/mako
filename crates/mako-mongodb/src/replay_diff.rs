//! An opt-in first differing path for every failing fixture case.
//! This diagnostic runs only after the ordered BSON byte comparison.
use super::*;

pub(super) fn report(case: &str, actual: &Document, expected: &Document) {
    let summary =
        compare_doc(actual, expected).unwrap_or_else(|| "BSON encoding mismatch".to_owned());
    eprintln!(
        "replay-diff\t{case}\t{}",
        summary.chars().take(300).collect::<String>()
    );
}

fn compare_doc(a: &Document, b: &Document) -> Option<String> {
    for ((x, u), (y, v)) in a.iter().zip(b.iter()) {
        if x != y {
            return Some(format!(" fields {x:?} vs {y:?}"));
        }
        if let Some(diff) = compare(u, v) {
            return Some(format!(".{}{diff}", x.as_str().unwrap_or("<raw>")));
        }
    }
    (a.len() != b.len()).then(|| format!(" field counts {} vs {}", a.len(), b.len()))
}

fn compare(a: &Bson, b: &Bson) -> Option<String> {
    match (a, b) {
        (Bson::Document(x), Bson::Document(y)) => compare_doc(x, y),
        (Bson::Array(x), Bson::Array(y)) => {
            for (i, (u, v)) in x.iter().zip(y).enumerate() {
                if let Some(d) = compare(u, v) {
                    return Some(format!("[{i}]{d}"));
                }
            }
            (x.len() != y.len()).then(|| format!(" lengths {} vs {}", x.len(), y.len()))
        }
        (Bson::Double(x), Bson::Double(y)) if x.to_bits() == y.to_bits() => None,
        (Bson::Double(_), Bson::Double(_)) => Some(format!(" {a:?} vs {b:?}")),
        _ if a == b => None,
        _ => Some(format!(" {a:?} vs {b:?}")),
    }
}

#[test]
fn mismatch_paths_preserve_order_types_and_signed_zero() {
    let a = doc! {"x":[{"k":-0.0,"n":7}]};
    let b = doc! {"x":[{"k":0.0,"n":7}]};
    assert!(compare_doc(&a, &b).unwrap().starts_with(".x[0].k "));
    let c = doc! {"x":[{"n":7,"k":-0.0}]};
    assert!(compare_doc(&a, &c).unwrap().starts_with(".x[0] fields "));
    let d = doc! {"x":[{"k":-0.0,"n":7_i64}]};
    assert!(compare_doc(&a, &d).unwrap().starts_with(".x[0].n "));
    assert!(compare_doc(&a, &a).is_none());
}
