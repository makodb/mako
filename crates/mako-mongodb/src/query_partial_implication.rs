//! Reference partial-filter eligibility. Array predicates keep independent
//! witnesses; separate clauses must not combine bounds on different elements.
use super::*;

impl Query {
    /// Remove FETCH clauses guaranteed by the selected partial index.
    /// Callers keep the whole hinted fallback predicate when no leading
    /// index predicate is usable.
    pub fn without_partial_guarantees(&self, spec: &Document) -> Result<Self> {
        let Ok(filter) = spec.get_document("partialFilterExpression") else {
            return Ok(self.clone());
        };
        let filter = Self::parse_partial(filter)?
            .root
            .normalize()
            .normalize_membership()?;
        fn residual(value: &Expression, filter: &Expression) -> Result<Expression> {
            if implies_expression(filter, value)? {
                return Ok(Expression::Always(true));
            }
            Ok(match value {
                Expression::And(children) => Expression::And(
                    children
                        .iter()
                        .map(|child| residual(child, filter))
                        .collect::<Result<_>>()?,
                ),
                Expression::Or(children) => Expression::Or(
                    children
                        .iter()
                        .map(|child| residual(child, filter))
                        .collect::<Result<_>>()?,
                ),
                _ => value.clone(),
            })
        }
        Ok(Self {
            root: residual(&self.root, &filter)?.normalize(),
            literal_id: false,
            classic_group: self.classic_group,
        })
    }

    pub fn permits_partial_index(&self, spec: &Document) -> Result<bool> {
        let Ok(filter) = spec.get_document("partialFilterExpression") else {
            return Ok(true);
        };
        let filter = Self::parse_partial(filter)?;
        let query = self.root.clone().normalize().normalize_membership()?;
        let filter = filter.root.normalize().normalize_membership()?;
        implies_expression(&query, &filter)
    }
}

fn all<T>(values: &[T], mut check: impl FnMut(&T) -> Result<bool>) -> Result<bool> {
    for value in values {
        crate::session_cache::check_interrupt()?;
        if !check(value)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn any<T>(values: &[T], mut check: impl FnMut(&T) -> Result<bool>) -> Result<bool> {
    for value in values {
        crate::session_cache::check_interrupt()?;
        if check(value)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn equivalent_expression(left: &Expression, right: &Expression) -> Result<bool> {
    crate::session_cache::check_interrupt()?;
    match (left, right) {
        (Expression::Always(left), Expression::Always(right)) => Ok(left == right),
        (Expression::Field(left_path, left), Expression::Field(right_path, right))
            if left_path == right_path =>
        {
            let left = super::secondary_assignments::predicate_identity(left)?;
            let right = super::secondary_assignments::predicate_identity(right)?;
            Ok(left.is_some() && left == right)
        }
        (Expression::And(left), Expression::And(right))
        | (Expression::Or(left), Expression::Or(right)) => {
            if left.len() != right.len() {
                return Ok(false);
            }
            let mut used = vec![false; right.len()];
            for child in left {
                crate::session_cache::check_interrupt()?;
                let mut found = false;
                for (position, other) in right.iter().enumerate() {
                    if !used[position] && equivalent_expression(child, other)? {
                        used[position] = true;
                        found = true;
                        break;
                    }
                }
                if !found {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn implies_expression(query: &Expression, filter: &Expression) -> Result<bool> {
    crate::session_cache::check_interrupt()?;
    if matches!(filter, Expression::Always(true)) {
        return Ok(true);
    }
    if matches!((query, filter), (Expression::Or(_), Expression::Or(_)))
        && equivalent_expression(query, filter)?
    {
        return Ok(true);
    }
    if let Expression::And(children) = filter {
        return all(children, |child| implies_expression(query, child));
    }
    if let Expression::And(children) = query {
        if any(children, |child| implies_expression(child, filter))? {
            return Ok(true);
        }
    }
    // The reference checks each filter alternative against the entire query.
    // It does not distribute a query OR across a different filter OR.
    if let Expression::Or(children) = filter {
        return any(children, |child| implies_expression(query, child));
    }
    if let Expression::Or(children) = query {
        return all(children, |child| implies_expression(child, filter));
    }
    match (query, filter) {
        (Expression::Field(left_path, left), Expression::Field(right_path, right))
            if left_path == right_path =>
        {
            implies_condition(left, right)
        }
        _ => Ok(false),
    }
}

fn implies_condition(query: &Condition, filter: &Condition) -> Result<bool> {
    crate::session_cache::check_interrupt()?;
    if let Condition::And(children) = filter {
        return all(children, |child| implies_condition(query, child));
    }
    if let Condition::In(children) = query {
        return all(children, |child| implies_condition(child, filter));
    }
    if let Condition::And(children) = query {
        if any(children, |child| implies_condition(child, filter))? {
            return Ok(true);
        }
    }
    match (query, filter) {
        (_, Condition::In(children)) => any(children, |child| implies_condition(query, child)),
        // Null comparisons do not establish index eligibility. Other leaf
        // predicates use their behavior for an absent value.
        // A conjunction must establish existence through one child. Falling
        // back to its runtime missing-value result would admit null ranges
        // that the reference subset rules do not admit.
        (Condition::And(_), Condition::Exists) => Ok(false),
        (Condition::Compare(_, Bson::Null), Condition::Exists) => Ok(false),
        (_, Condition::Exists) => Ok(!query.matches_single(None)?),
        (Condition::Compare(left_op, left), Condition::Compare(right_op, right)) => {
            implies_comparison(*left_op, left, *right_op, right)
        }
        // MongoDB's captured subset rules retain exact type predicates rather
        // than deriving a type predicate from an equality or narrower type set.
        (Condition::Types(left), Condition::Types(right)) => {
            Ok(left.diagnostic() == right.diagnostic())
        }
        (Condition::Regex(left), Condition::Regex(right)) => {
            Ok(left.predicate_identity() == right.predicate_identity())
        }
        (Condition::Geo(left), Condition::Geo(right)) => {
            Ok(crate::codec::encode(&left.source)? == crate::codec::encode(&right.source)?)
        }
        _ => Ok(false),
    }
}

fn implies_comparison(
    left_op: Comparison,
    left: &Bson,
    right_op: Comparison,
    right: &Bson,
) -> Result<bool> {
    use Comparison::*;
    // Subset comparisons retain BSON type brackets even for MinKey/MaxKey.
    // Identical NaN predicates are eligible, including the strict ranges.
    if rank(left) != rank(right) {
        return Ok(false);
    }
    if is_nan(left)
        && is_nan(right)
        && std::mem::discriminant(&left_op) == std::mem::discriminant(&right_op)
    {
        return Ok(true);
    }
    if matches!(left_op, Eq) || is_nan(left) && matches!(left_op, Gte | Lte) {
        return compare_predicate(Some(ValueView::Bson(left)), right_op, right);
    }
    if is_nan(left) || is_nan(right) {
        return Ok(false);
    }
    let order = compare(left, right)?;
    Ok(match (left_op, right_op) {
        (Gt | Gte, Gt | Gte) => {
            order == Ordering::Greater
                || order == Ordering::Equal && (matches!(left_op, Gt) || matches!(right_op, Gte))
        }
        (Lt | Lte, Lt | Lte) => {
            order == Ordering::Less
                || order == Ordering::Equal && (matches!(left_op, Lt) || matches!(right_op, Lte))
        }
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;

    fn decode(text: &str) -> Document {
        let bytes: Vec<_> = text
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        crate::codec::decode(&bytes).unwrap()
    }

    #[test]
    fn captured_partial_filter_eligibility() {
        let mut count = 0;
        let mut failures = Vec::new();
        for line in include_str!("../tests/fixtures/index_partial_implication.tsv")
            .lines()
            .chain(include_str!("../tests/fixtures/index_partial_implication_paths.tsv").lines())
            .chain(include_str!("../tests/fixtures/index_partial_implication_values.tsv").lines())
            .chain(include_str!("../tests/fixtures/index_partial_implication_logic.tsv").lines())
        {
            let fields: Vec<_> = line.split('\t').collect();
            let query = Query::parse(&decode(fields[1])).unwrap();
            let spec = decode(fields[2]);
            let actual = query.permits_partial_index(&spec).unwrap();
            let expected = fields[3] == "true";
            if actual != expected {
                failures.push(format!(
                    "case {}: actual {actual}, expected {expected}",
                    fields[0]
                ));
            }
            count += 1;
        }
        assert_eq!(count, 12056);
        assert!(
            failures.is_empty(),
            "{} eligibility differences:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    #[test]
    fn admitted_queries_preserve_partial_membership_with_arrays_and_missing_values() {
        let values = vec![
            Bson::Null,
            Bson::Int32(-1),
            Bson::Int32(0),
            Bson::Int32(1),
            Bson::Int64(2),
            Bson::Double(f64::NAN),
            Bson::Double(f64::INFINITY),
            Bson::String("one".into()),
            Bson::Boolean(true),
            Bson::Document(doc! {"x": 1}),
            Bson::Array(vec![]),
            Bson::Array(vec![Bson::Null]),
            Bson::Array(vec![Bson::Int32(-1), Bson::Int32(2)]),
            Bson::Array(vec![Bson::Int32(0), Bson::Int32(1)]),
            Bson::Array(vec![Bson::Array(vec![Bson::Int32(1)])]),
        ];
        for line in include_str!("../tests/fixtures/index_partial_implication.tsv").lines() {
            let fields: Vec<_> = line.split('\t').collect();
            let query = Query::parse(&decode(fields[1])).unwrap();
            let spec = decode(fields[2]);
            if !query.permits_partial_index(&spec).unwrap() {
                continue;
            }
            let filter =
                Query::parse_partial(spec.get_document("partialFilterExpression").unwrap())
                    .unwrap();
            for value in std::iter::once(None).chain(values.iter().map(Some)) {
                for m in [0, 1, 2] {
                    let mut document = doc! {"m":m};
                    if let Some(value) = value {
                        document.insert("k", value.clone());
                        document.insert("n", value.clone());
                    }
                    if query.matches(&document).unwrap() {
                        assert!(
                            filter.matches(&document).unwrap(),
                            "case {}: {document:?}",
                            fields[0]
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn geographic_partial_index_requires_the_same_path_and_shape() {
        let inside = doc! {"$geoWithin":{"$box":[[0,0],[1,1]]}};
        let filter = doc! {"loc":inside.clone()};
        let spec = doc! {"key":{"tag":1}, "partialFilterExpression":filter.clone()};
        let query = Query::parse(&doc! {"loc":inside.clone(),"tag":1}).unwrap();
        assert!(query.permits_partial_index(&spec).unwrap());
        let residual = query.without_partial_guarantees(&spec).unwrap();
        assert!(residual.matches(&doc! {"tag":1}).unwrap());
        assert!(!residual.matches(&doc! {"tag":2}).unwrap());
        for different in [
            doc! {"other":inside},
            doc! {"loc":{"$geoWithin":{"$box":[[0,0],[2,2]]}}},
            doc! {"loc":{"$geoIntersects":{"$geometry":[0,0]}}},
        ] {
            assert!(!Query::partial_equivalent(&filter, &different).unwrap());
            assert!(!Query::parse(&different)
                .unwrap()
                .permits_partial_index(&spec)
                .unwrap());
        }
    }

    #[test]
    fn partial_implication_observes_command_interruption() {
        let query = Query::parse(&doc! {"$or":[{"n":1},{"n":2}]}).unwrap();
        let filter = Query::parse_partial(&doc! {"n":{"$exists":true}}).unwrap();
        let _scope = crate::session_cache::Scope::new(crate::session_cache::Cache::new(4));
        let token = crate::session_cache::current_token().unwrap();
        crate::session_cache::mark_interrupted(&token, 11601);
        assert_eq!(
            implies_expression(&query.root, &filter.root)
                .unwrap_err()
                .code,
            11601
        );
    }
}
