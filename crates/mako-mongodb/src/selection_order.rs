//! Deterministic heap, sort and order-statistic permutations for BSON ties.
use crate::error::Result;
use std::cmp::Ordering;

type Compare<'a, T> = &'a dyn Fn(&T, &T) -> Result<Ordering>;

/// Keep the first K competitive records. The returned record, if any,
/// was rejected or displaced and no longer counts toward the memory limit.
pub(crate) fn retain_top<T>(
    rows: &mut Vec<T>,
    incoming: T,
    limit: Option<usize>,
    compare: Compare<'_, T>,
) -> Result<Option<T>> {
    if limit == Some(rows.len()) {
        if rows.is_empty() || compare(&incoming, &rows[0])? != Ordering::Less {
            return Ok(Some(incoming));
        }
        pop_heap(rows, compare)?;
        let last = rows.len() - 1;
        let removed = std::mem::replace(&mut rows[last], incoming);
        push_heap(rows, last, compare)?;
        Ok(Some(removed))
    } else {
        rows.push(incoming);
        if limit == Some(rows.len()) {
            make_heap(rows, compare)?;
        }
        Ok(None)
    }
}

pub(crate) fn order_top<T>(
    rows: &mut [T],
    limit: Option<usize>,
    compare: Compare<'_, T>,
) -> Result<()> {
    if limit == Some(rows.len()) {
        sort_heap(rows, compare)
    } else {
        compatibility_sort(rows, compare)
    }
}

pub(crate) fn push_heap<T>(
    values: &mut [T],
    mut position: usize,
    compare: Compare<'_, T>,
) -> Result<()> {
    while position > 0 {
        let parent = (position - 1) / 2;
        if compare(&values[parent], &values[position])? != Ordering::Less {
            break;
        }
        values.swap(parent, position);
        position = parent;
    }
    Ok(())
}

pub(crate) fn pop_heap<T>(values: &mut [T], compare: Compare<'_, T>) -> Result<()> {
    if values.len() < 2 {
        return Ok(());
    }
    let remaining = values.len() - 1;
    values.swap(0, remaining);
    adjust_heap(&mut values[..remaining], 0, compare)
}

fn adjust_heap<T>(values: &mut [T], mut position: usize, compare: Compare<'_, T>) -> Result<()> {
    // Descend to a leaf, choosing the right child on equal values, then raise
    // the displaced entry. An early-stop sift changes equal BSON payloads.
    let top = position;
    while position < values.len() / 2 {
        let left = position * 2 + 1;
        let right = left + 1;
        let child = if right < values.len()
            && compare(&values[left], &values[right])? != Ordering::Greater
        {
            right
        } else {
            left
        };
        values.swap(position, child);
        position = child;
    }
    while position > top {
        let parent = (position - 1) / 2;
        if compare(&values[parent], &values[position])? != Ordering::Less {
            break;
        }
        values.swap(parent, position);
        position = parent;
    }
    Ok(())
}

pub(crate) fn make_heap<T>(values: &mut [T], compare: Compare<'_, T>) -> Result<()> {
    for root in (0..values.len() / 2).rev() {
        adjust_heap(values, root, compare)?;
    }
    Ok(())
}

pub(crate) fn sort_heap<T>(values: &mut [T], compare: Compare<'_, T>) -> Result<()> {
    for end in (2..=values.len()).rev() {
        pop_heap(&mut values[..end], compare)?;
    }
    Ok(())
}

// The pinned Linux reference uses median-of-three introsort with a 16-entry
// insertion threshold. Its tie permutations are observable for numerically
// equal BSON values. This independent, fallible implementation keeps that
// ordering without depending on Rust's evolving unstable-sort algorithm.
pub(crate) fn compatibility_sort<T>(values: &mut [T], compare: Compare<'_, T>) -> Result<()> {
    if values.len() < 2 {
        return Ok(());
    }
    let depth = 2 * values.len().ilog2();
    partition_sort(values, depth, compare)?;
    for index in 1..values.len() {
        let mut position = index;
        while position > 0 && compare(&values[position], &values[position - 1])? == Ordering::Less {
            values.swap(position, position - 1);
            position -= 1;
        }
    }
    Ok(())
}

fn partition_sort<T>(mut values: &mut [T], mut depth: u32, compare: Compare<'_, T>) -> Result<()> {
    while values.len() > 16 {
        if depth == 0 {
            make_heap(values, compare)?;
            return sort_heap(values, compare);
        }
        depth -= 1;
        let left = partition(values, compare)?;
        let (lower, upper) = values.split_at_mut(left);
        partition_sort(upper, depth, compare)?;
        values = lower;
    }
    Ok(())
}

fn partition<T>(values: &mut [T], compare: Compare<'_, T>) -> Result<usize> {
    let (a, b, c) = (1, values.len() / 2, values.len() - 1);
    let median = if compare(&values[a], &values[b])? == Ordering::Less {
        if compare(&values[b], &values[c])? == Ordering::Less {
            b
        } else if compare(&values[a], &values[c])? == Ordering::Less {
            c
        } else {
            a
        }
    } else if compare(&values[a], &values[c])? == Ordering::Less {
        a
    } else if compare(&values[b], &values[c])? == Ordering::Less {
        c
    } else {
        b
    };
    values.swap(0, median);
    let (mut left, mut right) = (1, values.len());
    loop {
        while compare(&values[left], &values[0])? == Ordering::Less {
            left += 1;
        }
        right -= 1;
        while compare(&values[0], &values[right])? == Ordering::Less {
            right -= 1;
        }
        if left >= right {
            break;
        }
        values.swap(left, right);
        left += 1;
    }
    Ok(left)
}

/// Quickselect uses the same pivot and tie partition as the pinned reference.
/// Its depth guard bounds adversarial inputs with a heap selection fallback.
pub(crate) fn compatibility_select<T>(
    mut values: &mut [T],
    mut rank: usize,
    compare: Compare<'_, T>,
) -> Result<()> {
    assert!(rank < values.len());
    let mut depth = 2 * values.len().ilog2();
    while values.len() > 3 {
        if depth == 0 {
            let size = rank + 1;
            for root in (0..size / 2).rev() {
                adjust_heap(&mut values[..size], root, compare)?;
            }
            for index in size..values.len() {
                if compare(&values[index], &values[0])? == Ordering::Less {
                    values.swap(index, 0);
                    adjust_heap(&mut values[..size], 0, compare)?;
                }
            }
            values.swap(0, rank);
            return Ok(());
        }
        depth -= 1;
        let split = partition(values, compare)?;
        if rank < split {
            values = &mut values[..split];
        } else {
            values = &mut values[split..];
            rank -= split;
        }
    }
    for index in 1..values.len() {
        let mut position = index;
        while position > 0 && compare(&values[position], &values[position - 1])? == Ordering::Less {
            values.swap(position, position - 1);
            position -= 1;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_preserves_rank_and_partition_for_adversarial_orders() {
        for size in [3usize, 17, 129, 4097, 12000] {
            for pattern in 0..6 {
                let original: Vec<_> = (0..size)
                    .map(|i| match pattern {
                        0 => i,
                        1 => size - i,
                        2 => i.min(size - i),
                        3 => i * 37 % size,
                        4 => i % 3,
                        _ => {
                            if i % 2 == 0 {
                                i / 2
                            } else {
                                size - i / 2
                            }
                        }
                    })
                    .collect();
                let mut sorted = original.clone();
                sorted.sort_unstable();
                let mut selected = original;
                for rank in [size / 2, 0, size - 1, size / 3, size / 2] {
                    compatibility_select(&mut selected, rank, &|a, b| Ok(a.cmp(b))).unwrap();
                    assert_eq!(selected[rank], sorted[rank]);
                    assert!(selected[..rank].iter().all(|v| *v <= selected[rank]));
                    assert!(selected[rank + 1..].iter().all(|v| *v >= selected[rank]));
                }
            }
        }
    }
}
