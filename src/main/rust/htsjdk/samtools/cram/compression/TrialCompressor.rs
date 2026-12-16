//! Compare complete compressed lengths, use the accumulated winner for a
//! fixed span, then retry with half the weight on preceding trials.
#![allow(non_snake_case)]
use super::super::structure::{block::BlockCompressionMethod as Method, CRAMCodecModelContext};
use super::ExternalCompressor;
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
            return Err(io::Error::new(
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
        if let Some(winner) = self.winner.get() {
            if self.until_retrial.get() > 0 {
                self.until_retrial.set(self.until_retrial.get() - 1);
                return self.select(winner)?.compress(data, context);
            }
            self.remaining.set(self.trials);
            self.winner.set(None);
            for total in &self.totals {
                total.set(total.get() / 2);
            }
        }
        let mut results = Vec::with_capacity(self.candidates.len());
        for (codec, total) in self.candidates.iter().zip(&self.totals) {
            let bytes = codec.compress(data, context)?;
            total.set(total.get().wrapping_add(bytes.len() as i64));
            results.push(bytes);
        }
        self.remaining.set(self.remaining.get().wrapping_sub(1));
        let complete = self.remaining.get() == 0;
        let mut best = 0;
        let metric = |index: usize| {
            if complete {
                self.totals[index].get()
            } else {
                results[index].len() as i64
            }
        };
        for i in 1..results.len() {
            if metric(i) < metric(best) {
                best = i;
            }
        }
        if complete {
            self.winner.set(Some(best));
            self.until_retrial.set(self.span);
        }
        self.select(best)?;
        Ok(results.swap_remove(best))
    }
    /// During a trial the first candidate decodes, even if another candidate
    /// was smaller on the preceding block. Use the block method to decode
    /// an individual trial result.
    fn uncompress<'a>(&self, data: &'a [u8]) -> io::Result<Cow<'a, [u8]>> {
        self.candidates[self.winner.get().unwrap_or(0)].uncompress(data)
    }
    fn getMethod(&self) -> io::Result<Method> {
        self.method.get().ok_or_else(|| {
            io::Error::new(
                ErrorKind::InvalidInput,
                "Compression method has not been determined yet — compress() must be called before getMethod()",
            )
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
