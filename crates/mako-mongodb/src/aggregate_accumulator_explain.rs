//! Canonical accumulator syntax after expression optimization.
use super::{Bson, Expression, Kind, Result, Spec};
use bson::{doc, Document};

fn serialize(expr: &Expression) -> Result<Bson> {
    expr.serialize_for_plan()?
        .materialize(crate::expression::MAX_RESULT_BYTES)
}

impl Spec {
    pub(in super::super) fn explain(&self) -> Result<Document> {
        let input = serialize(&self.expression)?;
        let initializer = || serialize(self.initializer.as_ref().expect("accumulator initializer"));
        let op = match self.kind {
            Kind::Sum => "$sum",
            Kind::Average => "$avg",
            Kind::PopulationDeviation => "$stdDevPop",
            Kind::SampleDeviation => "$stdDevSamp",
            Kind::First => "$first",
            Kind::Last => "$last",
            Kind::FirstN => "$firstN",
            Kind::LastN => "$lastN",
            Kind::MinimumN => "$minN",
            Kind::MaximumN => "$maxN",
            Kind::Top => "$top",
            Kind::Bottom => "$bottom",
            Kind::TopN => "$topN",
            Kind::BottomN => "$bottomN",
            Kind::Median => "$median",
            Kind::Percentile => "$percentile",
            Kind::Minimum => "$min",
            Kind::Maximum => "$max",
            Kind::Push => "$push",
            Kind::Set => "$addToSet",
            Kind::MergeObjects => "$mergeObjects",
            Kind::Javascript => "$accumulator",
            Kind::Reduce => "$_internalJsReduce",
        };
        let operand = match self.kind {
            Kind::FirstN | Kind::LastN | Kind::MinimumN | Kind::MaximumN => {
                Bson::Document(doc! {"n":initializer()?, "input":input})
            }
            Kind::Top | Kind::Bottom | Kind::TopN | Kind::BottomN => {
                let mut fields = Document::new();
                if matches!(self.kind, Kind::TopN | Kind::BottomN) {
                    fields.insert("n", initializer()?);
                }
                fields.insert("output", input);
                fields.insert("sortBy", self.sort.as_ref().unwrap().diagnostic_pattern());
                Bson::Document(fields)
            }
            Kind::Median | Kind::Percentile => {
                let mut fields = doc! {"input":input};
                if matches!(self.kind, Kind::Percentile) {
                    fields.insert("p", self.probabilities.as_ref().unwrap().clone());
                }
                fields.insert("method", "approximate");
                Bson::Document(fields)
            }
            Kind::Javascript => self
                .scripts
                .as_ref()
                .unwrap()
                .describe(initializer()?, input),
            Kind::Reduce => {
                Bson::Document(doc! {"data":input, "eval":self.reduce.as_deref().unwrap()})
            }
            _ => input,
        };
        let mut document = Document::new();
        document.insert(op, operand);
        Ok(document)
    }
}
