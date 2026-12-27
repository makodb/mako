//! Startup verbosity accepts a document with bare or quoted component
//! names and integer leaves. Never interpret the argument as JavaScript.
use bson::{Bson, Document};

struct Input<'a>(&'a str);

impl<'a> Input<'a> {
    fn take(&mut self, token: char) -> bool {
        self.0 = self.0.trim_start();
        if let Some(tail) = self.0.strip_prefix(token) {
            self.0 = tail;
            true
        } else {
            false
        }
    }

    fn part(&mut self, accept: impl Fn(char) -> bool) -> &'a str {
        self.0 = self.0.trim_start();
        let (token, tail) = self
            .0
            .split_at(self.0.find(|c| !accept(c)).unwrap_or(self.0.len()));
        self.0 = tail;
        token
    }

    fn key(&mut self) -> Option<&'a str> {
        let quote = ['"', '\''].into_iter().find(|&q| self.take(q));
        let key = if let Some(q) = quote {
            let (key, rest) = self.0.split_once(q)?;
            self.0 = rest;
            key
        } else {
            self.part(|c| c.is_ascii_alphanumeric())
        };
        (!key.is_empty() && self.take(':')).then_some(key)
    }

    fn object(&mut self, depth: u8) -> Option<Document> {
        // Root, component, subcomponent. Only numeric leaves below that.
        if depth > 2 || !self.take('{') {
            return None;
        }
        let mut doc = Document::new();
        if self.take('}') {
            return Some(doc);
        }
        loop {
            let key = self.key()?;
            let value = if self.0.trim_start().starts_with('{') {
                Bson::Document(self.object(depth + 1)?)
            } else {
                let text = self.part(|c| c == '-' || c.is_ascii_digit());
                Bson::Int32(text.parse().ok()?)
            };
            if doc.insert(key, value).is_some() {
                return None;
            }
            if self.take('}') {
                return Some(doc);
            }
            if !self.take(',') {
                return None;
            }
        }
    }
}

pub(super) fn parse(value: &str) -> Result<Document, String> {
    let mut input = Input(value);
    input
        .object(0)
        .filter(|_| input.0.trim().is_empty())
        .ok_or_else(|| {
            "logComponentVerbosity requires a component document with integer levels".into()
        })
}
