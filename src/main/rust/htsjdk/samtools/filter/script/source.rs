//! Preparation of the source text of a script.
//!
//! The engine runs ECMAScript, and a script expects Nashorn. The differences
//! that can be seen in the text are removed here, without changing the line
//! numbers:
//! - the additions of Nashorn to the language, see `syntax`,
//! - `for (i in list)`, which counts in numbers, and `text.length()`,
//! - the value of the script, see `Rewriter::script`.
//!
//! A script that needs Java classes is rejected before the first record. What
//! this check can't see, such as `this["Ja" + "va"]`, stops the script when it
//! gets there.

use super::{
    check::Check,
    jumps::Jumps,
    names::{constant_functions, Names},
    rewrite::Rewriter,
    syntax::{parse, Fault, Statement, SyntaxError, USUAL_NEED},
    types::Types,
};

/// Names of the functions that the rewritten script calls.
pub(super) const VALUES: &str = "__scriptValues";
pub(super) const KEYS: &str = "__scriptKeys";
pub(super) const LENGTH: &str = "__scriptLength";
pub(super) const SOURCE: &str = "__scriptSource";
pub(super) const DATE: &str = "__scriptDate";
pub(super) const EITHER: &str = "__scriptEither";
pub(super) const DIVISOR: &str = "__scriptDivisor";
/// The parameter of the functions that `EITHER` gets.
pub(super) const PART: &str = "__scriptPart";
/// The variable that holds the value of the script.
pub(super) const RESULT: &str = "__scriptResult";

/// Global names of Nashorn that this binding doesn't offer, with the result
/// of `typeof`.
pub(super) const UNAVAILABLE_GLOBALS: &[(&str, &str)] = &[
    ("JSAdapter", "function"),
    ("Java", "object"),
    ("JavaImporter", "function"),
    ("Packages", "object"),
    ("__DIR__", "string"),
    ("__FILE__", "string"),
    ("__LINE__", "number"),
    ("com", "object"),
    ("context", "object"),
    ("edu", "object"),
    ("engine", "object"),
    ("exit", "function"),
    ("java", "object"),
    ("javafx", "object"),
    ("javax", "object"),
    ("load", "function"),
    ("loadWithNewGlobal", "function"),
    ("org", "object"),
    ("quit", "function"),
];

/// The functions of the object `Java` that this binding lacks.
pub(super) const JAVA: &[&str] = &[
    "asJSONCompatible",
    "extend",
    "isJavaFunction",
    "isJavaMethod",
    "isJavaObject",
    "isScriptFunction",
    "isScriptObject",
    "isType",
    "super",
    "synchronized",
    "to",
    "type",
    "typeName",
];

/// Methods that a class of this binding doesn't offer.
pub(crate) type Missing = (&'static str, &'static [&'static str]);

/// How a script treats the name of a bound object, such as `variant`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Binding {
    /// The script only reads it.
    #[default]
    Read,
    /// The script can assign to it. The new value then hides the object.
    Assigned,
    /// The script declares a variable with this name, which hides the object
    /// from the start.
    Declared,
}

/// A script in the form that the engine can run.
pub(crate) struct Prepared {
    /// Functions to define once.
    pub(crate) functions: String,
    /// The text to evaluate for every record.
    pub(crate) text: String,
    pub(crate) uses: Uses,
}

/// What the script can do, as far as the binding has to know.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Uses {
    /// It can assign to an element of an array.
    pub(crate) element_changes: bool,
    /// It can assign to a property of an object.
    pub(crate) property_changes: bool,
    /// It can read what RegExp remembers of the last match.
    pub(crate) last_match: bool,
    /// It can use a regular expression that Nashorn may treat in another way.
    pub(crate) expressions: bool,
    /// It can call a function of Array.prototype for another object.
    pub(crate) lends_array_functions: bool,
    pub(crate) header: Binding,
    pub(crate) record: Binding,
}

/// Prepare a script that doesn't need more than `limit` KB of the stack.
/// `missing` names the methods that the binding lacks, and `key` the variable
/// of the record.
pub(crate) fn prepare(
    source: &str,
    key: &str,
    missing: &[Missing],
    limit: usize,
) -> Result<Prepared, Unfit> {
    let (script, need) = parse(source, limit).map_err(|error| unfit(source, &error))?;
    let names = Names::collect(&script);
    if let Some((position, reason)) = Check::new(&names, missing).run(&script) {
        let line = line(source, position);
        return Err(Unfit::Unavailable(format!("Line {line}: {reason}")));
    }
    check_jumps(source, &script)?;
    let types = Types::collect(&script, &names);
    let mut rewriter = Rewriter::new(source, &names, types);
    rewriter.constant = constant_functions(&script, &names);
    let text = rewriter.script(&script, RESULT);
    check_need(need, &rewriter, limit)?;
    let binding = |key: &str| {
        if names.globals.contains(key) {
            Binding::Declared
        } else if names.assigned.contains(key) || names.properties.contains(key) || names.evaluates
        {
            Binding::Assigned
        } else {
            Binding::Read
        }
    };
    Ok(Prepared {
        functions: rewriter.functions,
        text,
        uses: Uses {
            header: binding("header"),
            record: binding(key),
            ..names.uses
        },
    })
}

/// Why a text can't be evaluated.
pub(crate) enum Unfit {
    /// Nashorn rejects the text as well.
    Syntax(String),
    Unavailable(String),
    /// The text needs more of the stack than the limit allows.
    Deep(String),
}

/// What the rewriter has put around the expressions needs a part of the stack
/// as well.
fn check_need(need: usize, rewriter: &Rewriter<'_>, limit: usize) -> Result<(), Unfit> {
    if need + rewriter.most_added > limit {
        return Err(Unfit::Deep(unavailable(DEEP)));
    }
    Ok(())
}

/// Prepare the text that a script gives to `eval`. `result` names a variable
/// for its value.
pub(super) fn prepare_evaluated(source: &str, result: &str) -> Result<String, Unfit> {
    let (script, need) = parse(source, USUAL_NEED).map_err(|error| unfit(source, &error))?;
    let mut names = Names::collect(&script);
    // The rest of the script can call the functions of this text.
    names.indirect = true;
    // Such a variable would hide the object from the next record on.
    for name in ["header", "record", "variant"] {
        if names.globals.contains(name) {
            let what = format!("A declaration of {name} in an evaluated text");
            return Err(Unfit::Unavailable(unavailable(&what)));
        }
    }
    check_jumps(source, &script)?;
    let types = Types::collect(&script, &names);
    let mut rewriter = Rewriter::new(source, &names, types);
    let text = rewriter.script(&script, result);
    check_need(need, &rewriter, USUAL_NEED)?;
    Ok(text)
}

fn check_jumps(source: &str, script: &[Statement]) -> Result<(), Unfit> {
    Jumps::default().mixed(script).map_or(Ok(()), |position| {
        let line = line(source, position);
        let reason = unavailable("A choice of jumps out of nested finally blocks");
        Err(Unfit::Unavailable(format!("Line {line}: {reason}")))
    })
}

fn line(source: &str, position: usize) -> usize {
    source[..position].matches('\n').count() + 1
}
fn unfit(source: &str, error: &SyntaxError) -> Unfit {
    let message = format!("Line {}: {}", line(source, error.position), error.message);
    match error.fault {
        Fault::Syntax => Unfit::Syntax(message),
        Fault::Unavailable => Unfit::Unavailable(message),
        Fault::Deep => Unfit::Deep(message),
    }
}

pub(super) const DEEP: &str = "Such a deep nesting";

pub(super) fn unavailable(what: &str) -> String {
    format!("{what} is not available to script filters in this implementation.")
}
