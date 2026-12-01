//! Account for the reference response builder before appending the next row.
use crate::MAX_BSON_BYTES;

pub(crate) struct Budget {
    bytes: usize,
    count: usize,
    reserve: usize,
    fixed_overhead: Option<usize>,
}

impl Budget {
    pub fn find(first: bool) -> Self {
        let mut budget = Self::aggregate(first);
        // Find's batched executor reserves the empty resume token even in its
        // first response. Aggregation reserves it only for getMore.
        budget.reserve = 5;
        budget
    }

    pub fn aggregate(first: bool) -> Self {
        Self {
            // The builder includes the OP_MSG prefix and open cursor/array.
            // Namespace and cursor-id fields are appended after the batch.
            bytes: if first { 53 } else { 52 },
            count: 0,
            reserve: if first { 0 } else { 5 },
            fixed_overhead: None,
        }
    }

    pub fn catalog(first: bool) -> Self {
        if !first {
            return Self::find(false);
        }
        // listCollections builds its initial typed response using the maximum
        // possible BSON array-index width, without a response-envelope charge.
        Self {
            bytes: 0,
            count: 0,
            reserve: 0,
            fixed_overhead: Some(9),
        }
    }

    pub fn documents() -> Self {
        Self {
            bytes: 0,
            count: 0,
            reserve: 0,
            fixed_overhead: Some(0),
        }
    }

    pub fn accepts(&self, bytes: usize) -> bool {
        self.count == 0
            || self
                .bytes
                .saturating_add(bytes)
                .saturating_add(self.reserve)
                <= MAX_BSON_BYTES
    }

    pub fn push(&mut self, bytes: usize) {
        self.bytes += bytes
            + self
                .fixed_overhead
                .unwrap_or_else(|| self.count.to_string().len() + 2);
        self.count += 1;
    }
}
