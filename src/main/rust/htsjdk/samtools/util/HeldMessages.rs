/*
 * The MIT License
 *
 * Copyright (c) 2026 RuHTSJDK contributors
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */
//! Messages of a reader that reads ahead of its caller. There is no counterpart in HTSJDK.
//!
//! A program that gives records to other threads can find out late that one of them has failed
//! at an early record. A single thread would not have read further, so it would not have printed
//! what the reader has to say about the rest of the input. With [`hold`] the messages of a
//! thread wait until the program knows which of them belong to the run.

use super::parallelism::lock;
use super::Log;
use std::{
    cell::RefCell,
    marker::PhantomData,
    mem,
    sync::{Arc, Mutex},
};

thread_local! {
    static HELD: RefCell<Option<Vec<HeldMessage>>> = const { RefCell::new(None) };
}

/// `None` once it is printed.
type Later = Arc<Mutex<Option<Vec<HeldMessage>>>>;

#[derive(Debug)]
enum Kind {
    Log(String),
    /// A line for `System.err`, which passes the stream of `Log` by.
    Err(String),
    /// What a [`Place`] receives until this is printed.
    Later(Later),
}

// Equivalence: EQH-HELD-MESSAGES
/// A message that is not printed yet.
#[derive(Debug)]
pub struct HeldMessage {
    kind: Kind,
    early: bool,
}
impl HeldMessage {
    pub(super) fn new(text: String) -> Self {
        let kind = Kind::Log(text);
        Self { kind, early: false }
    }
    /// Whether nothing that happens under the [`Hold`] can keep it from being printed: its cause
    /// is older, or somebody has printed the messages of that time already.
    pub fn is_early(&self) -> bool {
        self.early
    }
    #[cfg(test)]
    pub(crate) fn text(&self) -> &str {
        match &self.kind {
            Kind::Log(text) | Kind::Err(text) => text,
            Kind::Later(_) => "",
        }
    }
    /// Print it where it would have gone.
    pub fn print(self) {
        match self.kind {
            Kind::Log(text) => Log::getGlobalPrintStream().emit(&text),
            Kind::Err(text) => crate::err_println!("{text}"),
            Kind::Later(list) => {
                let list = lock(&list).take();
                list.into_iter().flatten().for_each(Self::print);
            }
        }
    }
}

// Equivalence: EQH-HELD-MESSAGES
/// Holds the messages of the thread that has created it.
pub struct Hold(PhantomData<*const ()>);

// Equivalence: EQH-HELD-MESSAGES
/// Keep what readers print on this thread, until the result is dropped. Messages that nobody has
/// taken by then are lost, also if it is a second `hold` of the thread that takes their place.
#[must_use]
pub fn hold() -> Hold {
    HELD.with_borrow_mut(|held| *held = Some(Vec::new()));
    Hold(PhantomData)
}
impl Hold {
    /// The messages since the last call.
    pub fn take(&self) -> Vec<HeldMessage> {
        HELD.with_borrow_mut(|held| held.as_mut().map(mem::take).unwrap_or_default())
    }
}
impl Drop for Hold {
    fn drop(&mut self) {
        HELD.with_borrow_mut(Option::take);
    }
}

/// Keep a message, or give it back if the thread holds none.
fn keep(message: HeldMessage) -> Option<HeldMessage> {
    let mut message = Some(message);
    // A thread that ends holds nothing any more.
    let _ = HELD.try_with(|held| {
        if let Some(list) = &mut *held.borrow_mut() {
            list.extend(message.take());
        }
    });
    message
}
fn print_or_keep(message: HeldMessage) {
    if let Some(message) = keep(message) {
        message.print();
    }
}
pub(super) fn log(text: String) {
    print_or_keep(HeldMessage::new(text));
}
// Equivalence: EQH-HELD-MESSAGES
/// `err_println!` for a line that keeps its place among the messages of the thread.
pub(crate) fn err_line(text: String) {
    let kind = Kind::Err(text);
    print_or_keep(HeldMessage { kind, early: false });
}

// Equivalence: EQH-HELD-MESSAGES
/// Run `f`. The caller gets its messages and prints them with [`release`], or not at all.
pub(crate) fn apart<T>(f: impl FnOnce() -> T) -> (T, Vec<HeldMessage>) {
    /// The messages that the thread holds itself. They come back also after a panic.
    struct Outer(Option<Vec<HeldMessage>>);
    impl Drop for Outer {
        fn drop(&mut self) {
            HELD.set(self.0.take());
        }
    }
    let _outer = Outer(HELD.replace(Some(Vec::new())));
    let result = f();
    (result, HELD.take().unwrap_or_default())
}

/// Print messages now, or hold them if the thread does.
pub(crate) fn release(messages: Vec<HeldMessage>) {
    messages.into_iter().for_each(print_or_keep);
}

// Equivalence: EQH-HELD-MESSAGES
/// The time at which a reader finds a reason for messages that it prints only when it is closed.
#[derive(Debug)]
pub(crate) struct Place(Option<Later>);

// Equivalence: EQH-HELD-MESSAGES
pub(crate) fn place() -> Place {
    let list = Arc::new(Mutex::new(Some(Vec::new())));
    let kind = Kind::Later(list.clone());
    let kept = keep(HeldMessage { kind, early: false }).is_none();
    Place(kept.then_some(list))
}
impl Place {
    /// Run `f`. If its messages are held, they count as printed at the time of the place.
    pub(crate) fn print_with(self, f: impl FnOnce()) {
        let ((), mut messages) = apart(f);
        let mut place = self.0.as_ref().map(|list| lock(list));
        if let Some(list) = place.as_deref_mut().and_then(Option::as_mut) {
            list.append(&mut messages);
            return;
        }
        for message in &mut messages {
            message.early = true;
        }
        drop(place);
        release(messages);
    }
}

/// The class and the text of messages.
#[cfg(test)]
pub(crate) fn texts(messages: &[HeldMessage]) -> Vec<String> {
    let text = |message: &HeldMessage| match &message.kind {
        // Without the level and the time.
        Kind::Log(text) => text.splitn(3, '\t').nth(2).unwrap().trim_end().to_owned(),
        Kind::Err(text) => text.clone(),
        Kind::Later(list) => format!("later {:?}", texts(lock(list).as_deref().unwrap())),
    };
    messages.iter().map(text).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::htsjdk::samtools::{
        cram::{
            build::CRAMReferenceRegion,
            common::CramVersions,
            r#ref::{CRAMReferenceSource, ReferenceContext},
            structure::{
                block::Block, AlignmentContext, CompressionHeader, CompressionHeaderEncodingMap,
                Slice,
            },
        },
        util::{LogLevel, SequenceUtil},
        SAMSequenceDictionary, SAMSequenceRecord,
    };
    use std::{cell::RefCell, panic::AssertUnwindSafe, rc::Rc};

    fn log(text: &str) {
        Log::getInstance("Reader").warn([text]);
    }

    #[test]
    fn messages_apart_wait_for_their_release() {
        let held = hold();
        log("before");
        let (mut lost, mut found) = (None, None);
        let ((), dropped) = apart(|| {
            log("ahead");
            lost = Some(place());
        });
        let ((), messages) = apart(|| {
            log("read");
            found = Some(place());
        });
        log("written");
        drop(dropped);
        release(messages);
        lost.unwrap().print_with(|| log("closed too early"));
        found.unwrap().print_with(|| log("closed"));
        let messages = held.take();
        assert_eq!(
            texts(&messages),
            [
                "Reader\tbefore",
                "Reader\twritten",
                "Reader\tread",
                "later [\"Reader\\tclosed\"]"
            ]
        );
    }

    #[test]
    fn messages_of_the_thread_wait() {
        let early = place();
        let held = hold();
        assert!(held.take().is_empty());
        log("one");
        err_line("beside the log".to_owned());
        log("two");
        std::thread::spawn(|| assert!(HELD.with_borrow(Option::is_none)))
            .join()
            .unwrap();
        assert_eq!(
            texts(&held.take()),
            ["Reader\tone", "beside the log", "Reader\ttwo"]
        );

        let end = place();
        let first = held.take();
        assert_eq!(texts(&first), ["later []"]);
        end.print_with(|| log("end"));
        assert_eq!(texts(&first), [r#"later ["Reader\tend"]"#]);
        assert!(held.take().is_empty());
        assert!(!first[0].is_early());

        early.print_with(|| log("start"));
        let messages = held.take();
        assert_eq!(texts(&messages), ["Reader\tstart"]);
        assert!(messages[0].is_early());
        drop(held);
        assert!(HELD.with_borrow(Option::is_none));
    }

    #[test]
    fn a_message_is_made_without_printing_it() {
        let held = hold();
        let reader = Log::getInstance("Reader");
        assert!(reader.message(LogLevel::DEBUG, ["hidden"]).is_none());
        let message = reader.message(LogLevel::WARNING, ["part ", "two"]);
        assert!(held.take().is_empty());
        assert_eq!(
            texts(&message.into_iter().collect::<Vec<_>>()),
            ["Reader\tpart two"]
        );
    }

    /// The program can print a place before its reader is closed.
    #[test]
    fn a_printed_place_loses_nothing() {
        let held = hold();
        let end = place();
        held.take().into_iter().for_each(HeldMessage::print);
        end.print_with(|| log("end"));
        let messages = held.take();
        assert_eq!(texts(&messages), ["Reader\tend"]);
        assert!(messages[0].is_early());

        let end = place();
        log("held");
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| end.print_with(|| panic!())));
        assert!(result.is_err());
        assert_eq!(texts(&held.take()), ["later []", "Reader\theld"]);
    }

    #[test]
    fn messages_of_the_cram_decoder_wait() {
        let held = hold();
        // One data series, TC, with the encoding NULL and no parameters.
        let map = [5, 1, b'T', b'C', 0, 0];
        CompressionHeaderEncodingMap::fromInputStream(&mut &map[..]).unwrap();
        let unmapped = ReferenceContext::UNMAPPED_UNPLACED_CONTEXT;
        AlignmentContext::validateAlignmentContext(false, unmapped, 1, 1).unwrap();
        let expected = [
            "CompressionHeaderEncodingMap\tIgnoring obsolete CRAM dataseries: TC",
            "AlignmentContext\tUnmapped/unplaced alignment context with invalid start/span detected (1/1)",
        ];
        assert_eq!(texts(&held.take()), expected);
    }

    /// A contig of ten bases.
    struct Bases;
    impl CRAMReferenceSource for Bases {
        fn getReferenceBases(
            &mut self,
            _: &SAMSequenceRecord,
            _: bool,
        ) -> Result<Option<Vec<u8>>, String> {
            Ok(Some(b"ACGTACGTAC".to_vec()))
        }
        fn getReferenceBasesByRegion(
            &mut self,
            sequence: &SAMSequenceRecord,
            _: i32,
            _: i32,
        ) -> Result<Option<Vec<u8>>, String> {
            self.getReferenceBases(sequence, false)
        }
    }

    #[test]
    fn a_slice_behind_the_end_of_its_contig_warns_with_two_classes() {
        // Reference, start, span 50, no records, counter, one block, no content identifiers, no
        // embedded reference, and the digest of the bases.
        let mut header = vec![0, 1, 50, 0, 0, 1, 0, 0xff, 0xff, 0xff, 0xff, 0x0f];
        header.extend(SequenceUtil::calculateMD5(b"ACGTACGTAC", 0, 10).unwrap());
        let version = CramVersions::CRAM_v3;
        let mut data = Vec::new();
        for block in [
            Block::createRawSliceHeaderBlock(header),
            Block::createRawCoreDataBlock(Vec::new()),
        ] {
            block.unwrap().write(&version, &mut data).unwrap();
        }
        let compression = Rc::new(RefCell::new(CompressionHeader::new().unwrap()));
        let slice = Slice::fromInputStream(&version, compression, &mut data.as_slice(), 0).unwrap();
        let mut contigs = SAMSequenceDictionary::new();
        contigs
            .addSequence(SAMSequenceRecord::new("c", 10).unwrap())
            .unwrap();
        let mut source = Bases;
        let mut region = CRAMReferenceRegion::new(&mut source, &contigs);
        let held = hold();
        slice.normalizeCRAMRecords(&mut [], &mut region).unwrap();
        let expected = [
            "CRAMReferenceRegion\tThe bases of length 10 returned by the reference source do not satisfy the requested fragment length 50",
            "Slice\tSlice mapped outside of reference bases length 10: slice reference context=SINGLE_REFERENCE: 0, start=1, span=50, counter=0.",
        ];
        assert_eq!(texts(&held.take()), expected);
    }
}
