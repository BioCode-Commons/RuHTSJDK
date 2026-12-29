//! Compare complete compressed lengths, use the accumulated winner for a
//! fixed span, then retry with half the weight on preceding trials.
#![allow(non_snake_case)]
use super::super::structure::{block::BlockCompressionMethod as Method, CRAMCodecModelContext};
use super::{external_compressor::CompressionPlan, ExternalCompressor};
use crate::htsjdk::samtools::cram::thrown;
use std::{
    borrow::Cow,
    cell::Cell,
    fmt,
    io::{self, ErrorKind},
    rc::Rc,
};

pub struct TrialCompressor {
    candidates: Vec<Rc<dyn ExternalCompressor>>,
    totals: Vec<Cell<i64>>,
    trials: i32,
    span: i32,
    winner: Cell<Option<usize>>,
    remaining: Cell<i32>,
    until_retrial: Cell<i32>,
    method: Cell<Option<Method>>,
}

impl TrialCompressor {
    pub fn new(candidates: Vec<Rc<dyn ExternalCompressor>>) -> io::Result<Self> {
        if candidates.len() < 2 {
            return Err(thrown::argument(
                ErrorKind::InvalidInput,
                "TrialCompressor requires at least 2 candidates",
            ));
        }
        Ok(Self {
            totals: vec![Cell::new(0); candidates.len()],
            candidates,
            trials: 3,
            span: 70,
            winner: Cell::new(None),
            remaining: Cell::new(3),
            until_retrial: Cell::new(0),
            method: Cell::new(None),
        })
    }
    pub fn setNTrials(&mut self, n: i32) -> &mut Self {
        self.trials = n;
        self.remaining.set(n);
        self
    }
    pub fn setTrialSpan(&mut self, span: i32) -> &mut Self {
        self.span = span;
        self
    }
    /// The candidate that makes the next block. There is none if all of them are tried.
    fn next(&self) -> Option<usize> {
        let winner = self.winner.get()?;
        if self.until_retrial.get() > 0 {
            self.until_retrial.set(self.until_retrial.get() - 1);
            return Some(winner);
        }
        self.remaining.set(self.trials);
        self.winner.set(None);
        for total in &self.totals {
            total.set(total.get() / 2);
        }
        None
    }
    fn count(&self, index: usize, length: usize) {
        let total = &self.totals[index];
        total.set(total.get().wrapping_add(length as i64));
    }
    /// Choose the result of a trial whose lengths have been counted.
    fn choose(&self, lengths: &[usize]) -> usize {
        self.remaining.set(self.remaining.get().wrapping_sub(1));
        let complete = self.remaining.get() == 0;
        let mut best = 0;
        let metric = |index: usize| {
            if complete {
                self.totals[index].get()
            } else {
                lengths[index] as i64
            }
        };
        for i in 1..lengths.len() {
            if metric(i) < metric(best) {
                best = i;
            }
        }
        if complete {
            self.winner.set(Some(best));
            self.until_retrial.set(self.span);
        }
        best
    }
    fn select(&self, index: usize) -> io::Result<&dyn ExternalCompressor> {
        let codec = &*self.candidates[index];
        self.method.set(Some(codec.getMethod()?));
        Ok(codec)
    }
}

impl ExternalCompressor for TrialCompressor {
    fn compress<'a>(
        &self,
        data: &'a [u8],
        context: Option<&CRAMCodecModelContext>,
    ) -> io::Result<Cow<'a, [u8]>> {
        // Empty blocks still set the method, but consume no trial or span.
        if data.is_empty() {
            return self
                .select(self.winner.get().unwrap_or(0))?
                .compress(data, context);
        }
        if let Some(winner) = self.next() {
            return self.select(winner)?.compress(data, context);
        }
        let mut results = Vec::with_capacity(self.candidates.len());
        let mut lengths = Vec::with_capacity(self.candidates.len());
        for (index, codec) in self.candidates.iter().enumerate() {
            let bytes = codec.compress(data, context)?;
            self.count(index, bytes.len());
            lengths.push(bytes.len());
            results.push(bytes);
        }
        let best = self.choose(&lengths);
        self.select(best)?;
        Ok(results.swap_remove(best))
    }
    fn plan(&self, ahead: i32) -> Option<CompressionPlan> {
        // Each block that is settled before this one uses up at most one block of the span.
        let winner = self.winner.get();
        let winner = winner.filter(|_| self.until_retrial.get() > ahead);
        let candidates = match winner {
            Some(winner) => &self.candidates[winner..=winner],
            None => &self.candidates,
        };
        Some(CompressionPlan {
            first: winner.unwrap_or(0),
            codecs: candidates
                .iter()
                .map(|c| c.codec())
                .collect::<Option<_>>()?,
        })
    }
    fn settle(
        &self,
        plan: &CompressionPlan,
        mut results: Vec<Vec<u8>>,
    ) -> io::Result<(Method, Vec<u8>)> {
        let chosen = self.next().unwrap_or_else(|| {
            let lengths: Vec<_> = results.iter().map(Vec::len).collect();
            for (index, &length) in lengths.iter().enumerate() {
                self.count(index, length);
            }
            self.choose(&lengths)
        });
        let method = self.select(chosen)?.getMethod()?;
        Ok((method, results.swap_remove(chosen - plan.first)))
    }
    /// During a trial the first candidate decodes, even if another candidate
    /// was smaller on the preceding block. Use the block method to decode
    /// an individual trial result.
    fn uncompress<'a>(&self, data: &'a [u8]) -> io::Result<Cow<'a, [u8]>> {
        self.candidates[self.winner.get().unwrap_or(0)].uncompress(data)
    }
    fn getMethod(&self) -> io::Result<Method> {
        self.method.get().ok_or_else(|| {
            thrown::state(ErrorKind::InvalidInput, "Compression method has not been determined yet — compress() must be called before getMethod()")
        })
    }
}
impl fmt::Display for TrialCompressor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.method.get() {
            Some(method) => method.fmt(f),
            None => f.write_str("UNDETERMINED"),
        }
    }
}
