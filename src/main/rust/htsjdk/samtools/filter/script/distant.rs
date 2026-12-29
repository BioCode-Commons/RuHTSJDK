//! Engines for deeply nested scripts.
//!
//! The parser and the compiler of the engine recurse, and one parenthesis
//! inside of another takes about 35 KB of the stack. An overflow would end the
//! process. So the few scripts that need more than a thread is sure to have,
//! such as generated ones, get an engine on a thread of its own.

use super::{
    source::Unfit,
    syntax::{UNOPTIMISED, USUAL_NEED},
};
use crate::htsjdk::samtools::{
    filter::AbstractJavascriptFilter, util::RuntimeScriptException as Error,
};
use std::{
    cell::Cell,
    fmt::Display,
    hint::black_box,
    panic::resume_unwind,
    sync::mpsc::{channel, Receiver, Sender},
    thread::{Builder, JoinHandle},
};

/// What a script can use of the stack on such a thread, in KB. The first of
/// them that is enough counts, because some clusters limit the memory that a
/// process can ask for, whether it uses it or not.
const LIMITS: [usize; 3] = [8 << 10, 32 << 10, 128 << 10];

/// The part of the stack that remains for the functions that a script calls.
const MARGIN: usize = 8 << 20;

/// The memory that has to be left before the engine reads the script, and before
/// the first record. A process that gets
/// none ends at once, also in the middle of its output. The collector lets
/// `RETAINED_BYTES` of record data gather, and the rest is for the caller.
const SPARE: usize = 64 << 20;

/// Why there is no engine.
pub(crate) enum Refusal {
    /// The script needs more of the stack.
    Deep(Error),
    Other(Error),
}
impl From<Error> for Refusal {
    fn from(error: Error) -> Self {
        Self::Other(error)
    }
}
impl From<Unfit> for Refusal {
    fn from(reason: Unfit) -> Self {
        match reason {
            Unfit::Syntax(message) => Self::Other(AbstractJavascriptFilter::syntax_error(message)),
            Unfit::Unavailable(message) => Self::Other(Error::withMessage(message)),
            Unfit::Deep(message) => Self::Deep(Error::withMessage(message)),
        }
    }
}

/// Where the engine of a filter works. There, records go to it and come back.
pub(crate) enum Engine<Q, A> {
    Here(Box<AbstractJavascriptFilter>),
    There(Distant<Q, A>),
}

impl<Q: Send + 'static, A: Send + 'static> Engine<Q, A> {
    /// Create an engine with `create`, which gets the stack in KB that the
    /// script can use. `answer` serves an engine on another thread.
    pub(crate) fn new(
        create: impl Fn(usize) -> Result<AbstractJavascriptFilter, Refusal> + Clone + Send + 'static,
        answer: fn(&AbstractJavascriptFilter, Q) -> A,
    ) -> Result<Self, Error> {
        let mut outcome = create(USUAL_NEED).map(|engine| Self::Here(Box::new(engine)));
        for limit in LIMITS {
            if !matches!(outcome, Err(Refusal::Deep(_))) {
                break;
            }
            let create = create.clone();
            let stack = ((limit * UNOPTIMISED) << 10) + MARGIN;
            outcome = Distant::start(stack, move || create(limit), answer).map(Self::There);
        }
        outcome.map_err(|refusal| match refusal {
            Refusal::Deep(error) | Refusal::Other(error) => error,
        })
    }
}

pub(crate) struct Distant<Q, A> {
    questions: Option<Sender<Q>>,
    answers: Receiver<A>,
    thread: Cell<Option<JoinHandle<()>>>,
}

impl<Q: Send + 'static, A: Send + 'static> Distant<Q, A> {
    /// Create an engine with `create`. It gives `answer` to every question.
    fn start(
        stack: usize,
        create: impl FnOnce() -> Result<AbstractJavascriptFilter, Refusal> + Send + 'static,
        answer: fn(&AbstractJavascriptFilter, Q) -> A,
    ) -> Result<Self, Refusal> {
        let (questions, asked) = channel();
        let (answered, answers) = channel();
        let (created, creation) = channel();
        let work = move || {
            let engine = match has_spare(stack).and_then(|()| create()) {
                Ok(engine) => engine,
                Err(error) => {
                    // Nobody waits any longer if this fails.
                    let _ = created.send(Err(error));
                    return;
                }
            };
            let _ = created.send(Ok(()));
            for question in asked {
                if answered.send(answer(&engine, question)).is_err() {
                    return;
                }
            }
        };
        let thread = Builder::new().name("script filter".to_owned());
        let thread = thread
            .stack_size(stack)
            .spawn(work)
            .map_err(|error| too_little(stack, &error))?;
        let distant = Self {
            questions: Some(questions),
            answers,
            thread: Cell::new(Some(thread)),
        };
        match creation.recv() {
            Ok(created) => created?,
            Err(_) => distant.fail(),
        }
        has_spare(stack)?;
        Ok(distant)
    }

    pub(crate) fn ask(&self, question: Q) -> A {
        let sent = self.questions.as_ref().map(|asked| asked.send(question));
        match (sent, self.answers.recv()) {
            (Some(Ok(())), Ok(answer)) => answer,
            _ => self.fail(),
        }
    }

    /// Go on with the panic that ended the thread.
    fn fail(&self) -> ! {
        match self.thread.take().map(JoinHandle::join) {
            Some(Err(panic)) => resume_unwind(panic),
            _ => panic!("The thread of a script filter has ended"),
        }
    }
}

/// Whether the system still provides the memory `SPARE`.
fn has_spare(stack: usize) -> Result<(), Refusal> {
    let mut spare: Vec<u8> = Vec::new();
    let enough = spare.try_reserve_exact(SPARE);
    black_box(&spare);
    Ok(enough.map_err(|error| too_little(stack, &error))?)
}

fn too_little(stack: usize, reason: &dyn Display) -> Error {
    let size = (stack + SPARE) >> 20;
    Error::withMessage(format!(
        "The script nests its parentheses, operators or statements so deeply that it needs \
         a thread with at least {size} MB of memory, which the system doesn't provide: {reason}. \
         Raise the limit of the memory or of the threads, or split the script into more statements."
    ))
}

impl<Q, A> Drop for Distant<Q, A> {
    fn drop(&mut self) {
        // The thread ends when no more questions can come.
        self.questions = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
