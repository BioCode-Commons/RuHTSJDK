//! Changes of the text of a script, so that the engine gives it the meaning
//! that it has in Nashorn.

use super::{
    constants::{folded, is_literal, taken, truth, Folded},
    flow::{flow, is_last},
    names::{is_constant_text, Names},
    source::{DATE, DIVISOR, EITHER, KEYS, LENGTH, PART, SOURCE, VALUES},
    syntax::{
        children, Action, Body, Catch, Constant, Expression, ForIn, Function, Kind, Node, Start,
        Statement, Variable, DOUBT, EXPRESSION, FUNCTION,
    },
    types::{is_bitwise, Goal, Reading, Types},
};
use std::{collections::HashSet, ops::Range};

/// The variables of a rewritten loop.
const LOOP: &str = "__scriptLoop";
const INDEX: &str = "__scriptIndex";
const RETURN: &str = "__scriptReturn";
const KEPT: &str = "__scriptKept";
const FINALLY: &str = "__scriptFinally";
const AFTER: &str = "__scriptAfter";

/// The line ends of a text that is replaced.
fn lines_of(text: &str) -> String {
    text.chars().filter(|c| *c == '\n').collect()
}

/// Where the value of a `switch` goes: into a variable, except if all cases are
/// different constants with integers of 32 bits.
fn switched(cases: &[(Option<Expression>, Vec<Statement>)]) -> Goal {
    let mut seen = HashSet::new();
    let mut tests = cases.iter().filter_map(|(test, _)| test.as_ref());
    if tests.all(|test| matches!(folded(test), Some(Folded::Integer(value)) if seen.insert(value)))
    {
        Goal::Passed
    } else {
        Goal::Stored
    }
}

/// Replacement of a part of the source. An empty range inserts a text.
struct Edit {
    range: Range<usize>,
    text: String,
}

/// Where a list of statements is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Script,
    /// A block of the script, outside of any function.
    ScriptBlock,
    Function,
    FunctionBlock,
}
impl Place {
    fn inner(self) -> Self {
        match self {
            Self::Script | Self::ScriptBlock => Self::ScriptBlock,
            Self::Function | Self::FunctionBlock => Self::FunctionBlock,
        }
    }
    fn is_block(self) -> bool {
        matches!(self, Self::ScriptBlock | Self::FunctionBlock)
    }
}

pub(super) struct Rewriter<'t> {
    source: &'t str,
    names: &'t Names<'t>,
    types: Types<'t>,
    /// Where the function around the current place starts.
    place: Option<usize>,
    /// Where the current expression statement starts.
    start: Option<usize>,
    /// The number of parts that `Reading::Either` has found so far.
    parts: usize,
    /// The current place belongs to an operand of `EITHER`, which runs once for
    /// each reading, and something in there has an effect.
    repeats: bool,
    /// The stack in KB for the calls and the parentheses that have been put
    /// around the current place, and the most that any place needs.
    added: usize,
    pub(super) most_added: usize,
    /// In the order of the traversal. Edits at one position keep that order.
    edits: Vec<Edit>,
    /// The number of the statement `try` that a `return` has to leave first.
    leave: Option<usize>,
    /// Where the value of a `return` goes.
    returned: Goal,
    /// The statements that run after the current one in any case, one part of
    /// the source for each list around it.
    after: Vec<Range<usize>>,
    /// The variable for the values of expression statements.
    result: Option<String>,
    /// Where the value of an expression statement of the script goes behind the
    /// current statement, see `Rewriter::fate`,
    value: Goal,
    /// behind a statement around it that a jump can leave,
    jumped: Goal,
    /// and behind a `try` around it.
    thrown: Goal,
    /// Where the functions start that don't change between records, and their
    /// text, which is moved out of the script.
    pub(super) constant: HashSet<usize>,
    pub(super) functions: String,
}

impl<'t> Rewriter<'t> {
    pub(super) fn new(source: &'t str, names: &'t Names<'t>, types: Types<'t>) -> Self {
        Self {
            source,
            names,
            types,
            place: None,
            start: None,
            parts: 0,
            repeats: false,
            added: 0,
            most_added: 0,
            edits: Vec::new(),
            leave: None,
            returned: Goal::Passed,
            after: Vec::new(),
            result: None,
            value: Goal::Stored,
            jumped: Goal::Unused,
            thrown: Goal::Unused,
            constant: HashSet::new(),
            functions: String::new(),
        }
    }

    fn replace(&mut self, range: Range<usize>, text: impl Into<String>) {
        self.edits.push(Edit {
            range,
            text: text.into(),
        });
    }
    fn insert(&mut self, position: usize, text: impl Into<String>) {
        self.replace(position..position, text);
    }

    /// What has to stand before a text that starts with an operator or a
    /// parenthesis. At the start of a statement such a text would continue the
    /// line before if that has no semicolon.
    fn separator(&self, position: usize) -> &'static str {
        if self.start == Some(position) {
            "void 0,"
        } else {
            ""
        }
    }

    /// Apply the edits to a part of the source, and forget them. All edits
    /// from the number `first` on belong to that part.
    fn cut(&mut self, part: Range<usize>, first: usize) -> String {
        let mut edits = self.edits.split_off(first);
        edits.sort_by_key(|edit| edit.range.start);
        let mut output = String::with_capacity(part.len() + 16 * edits.len());
        let mut position = part.start;
        for edit in edits {
            append(&mut output, &self.source[position..edit.range.start]);
            append(&mut output, &edit.text);
            position = edit.range.end;
        }
        append(&mut output, &self.source[position..part.end]);
        output
    }

    /// The rewritten text of an expression that moves to another place.
    fn moved(&mut self, value: &'t Expression) -> String {
        let first = self.edits.len();
        self.expression(value, Goal::Stored);
        self.cut(value.range.clone(), first)
    }

    /// Rewrite the whole script. Its result is the value of the last
    /// expression statement that ran, inside of whatever other statement. That
    /// also holds for one in a `finally` block. The engine follows a later
    /// edition of ECMAScript, where most statements reset the value. So each
    /// expression statement stores its value in the variable `result`, unless
    /// the script ends with one.
    pub(super) fn script(&mut self, script: &'t [Statement], result: &str) -> String {
        self.statements(script, result);
        self.cut(0..self.source.len(), 0)
    }

    fn statements(&mut self, script: &'t [Statement], result: &str) {
        if !self.ends_with_boolean(script) {
            self.jumped = Goal::StoredOrUnused;
            self.thrown = Goal::StoredOrUnused;
        }
        let last = script
            .iter()
            .rev()
            .find(|last| !matches!(last.kind, Action::Empty | Action::Function(_)));
        let keeps_value = last.is_none_or(|last| matches!(last.kind, Action::Expression(_)));
        if keeps_value {
            self.list(script, Place::Script);
            return;
        }
        // "use strict" has to stay in front.
        let directives = script.iter().take_while(|first| directive(first)).count();
        match script[..directives].last() {
            Some(last) => {
                let text = self.source[last.range.clone()].trim_end_matches(';');
                self.insert(last.range.end, format!(";{result}={text};"));
            }
            None => self.insert(0, format!("{result}=void 0;")),
        }
        self.result = Some(result.to_owned());
        self.list(&script[directives..], Place::Script);
        self.insert(self.source.len(), format!("\n;{result};"));
    }

    fn list(&mut self, list: &'t [Statement], place: Place) {
        let last = list
            .iter()
            .position(|statement| is_last(statement) || flow(statement).never_ends);
        // Nothing around runs after a jump.
        let outer = last.map(|_| std::mem::take(&mut self.after));
        let end = last.map_or(list.last(), |last| list.get(last));
        let end = end.map_or(0, |last| last.range.end);
        let value = self.value;
        let fates = matches!(place, Place::Script | Place::ScriptBlock).then(|| {
            let mut fates = vec![value];
            for next in list.iter().skip(1).rev() {
                fates.push(self.fate(next, fates[fates.len() - 1]));
            }
            fates
        });
        let mut fates = fates.unwrap_or_default();
        for statement in list {
            let start = statement.range.end;
            self.after.push(start..end.max(start));
            self.value = fates.pop().unwrap_or(value);
            self.statement(statement, place);
            self.after.pop();
        }
        self.value = value;
        if let Some(outer) = outer {
            self.after = outer;
        }
    }

    /// Whether the result of the script is a boolean value on every way to the
    /// end, as it should be in a filter.
    fn ends_with_boolean(&self, script: &[Statement]) -> bool {
        let other = |action: &Action| match action {
            Action::Expression(value) => !self.types.is_boolean(value, None),
            _ => false,
        };
        let mut last = script.iter().rev();
        last.find(|last| finds(last, &other) || replaces_value(last))
            .is_some_and(|last| !finds(last, &other))
    }

    /// Nashorn keeps the value of an expression statement of the script in a
    /// variable, and calculates it in another way if nothing reads it. That is so
    /// if a later expression statement runs on every way to the end, and if the
    /// script ends with a boolean value. (With a number at the end it is not, and
    /// with other values it depends on the branches between them.) This finds the
    /// goal of a value before the statement `next` from the goal behind it.
    fn fate(&self, next: &Statement, behind: Goal) -> Goal {
        let flow = flow(next);
        if replaces_value(next) {
            self.thrown
        } else if behind == Goal::Unused {
            // Only a jump leads to another place.
            if flow.jumps || flow.never_ends {
                self.jumped
            } else {
                behind
            }
        } else if flow.jumps || flow.never_ends || has_value(next) {
            Goal::StoredOrUnused
        } else {
            behind
        }
    }

    /// After `n++`, and after a function without a name, a line that begins
    /// with a parenthesis is a new statement without any semicolon. Behind the
    /// changed text it would be a call.
    fn statement(&mut self, statement: &'t Statement, place: Place) {
        let (value, jumped, thrown) = (self.value, self.jumped, self.thrown);
        if value != Goal::Unused {
            match &statement.kind {
                Action::Try(_, _, last) => {
                    self.jumped = Goal::StoredOrUnused;
                    self.thrown = Goal::StoredOrUnused;
                    if last.as_ref().is_some_and(|last| has_value(last)) {
                        self.value = Goal::StoredOrUnused;
                    }
                }
                // One case can lead to the next one.
                Action::Switch(..) => {
                    self.jumped = Goal::StoredOrUnused;
                    self.value = Goal::StoredOrUnused;
                }
                Action::Expression(_) | Action::Block(_) | Action::If(..) => {}
                _ => self.jumped = Goal::StoredOrUnused,
            }
        }
        self.action(statement, place);
        (self.value, self.jumped, self.thrown) = (value, jumped, thrown);
        let text = &self.source[statement.range.clone()];
        let ended = match &statement.kind {
            Action::Expression(value) if matches!(value.kind, Kind::Function(_)) => true,
            Action::Return(_) if self.leave.is_some() => false,
            Action::Expression(_) | Action::Variables(_) | Action::Throw(_) | Action::Return(_) => {
                text.ends_with("++") || text.ends_with("--")
            }
            _ => false,
        };
        if ended {
            self.insert(statement.range.end, ";");
        }
    }

    fn action(&mut self, statement: &'t Statement, place: Place) {
        let inner = place.inner();
        match &statement.kind {
            Action::Expression(value) => {
                self.start = Some(value.range.start);
                let in_script = matches!(place, Place::Script | Place::ScriptBlock);
                let result = self.result.as_ref().filter(|_| in_script);
                if let Some(result) = result {
                    self.insert(value.range.start, format!("{result}=("));
                    self.expression(value, self.value);
                    self.insert(value.range.end, ")");
                } else {
                    if matches!(value.kind, Kind::Function(_)) {
                        // Nashorn takes a function without a name for a value.
                        self.insert(value.range.start, "void 0,");
                    }
                    if in_script {
                        self.expression(value, self.value);
                    } else {
                        self.unused(value);
                    }
                }
            }
            Action::Function(function) => {
                // In a block, Nashorn assigns the function to a variable when
                // the script gets there.
                if place.is_block() {
                    let name = function.name.as_deref().unwrap_or_default();
                    let lines = lines_of(&self.source[function.head.clone()]);
                    self.replace(function.head.clone(), format!("var {name}{lines}=function"));
                    self.function(function);
                    self.insert(function.range.end, ";");
                    return;
                }
                let first = self.edits.len();
                self.function(function);
                if self.constant.contains(&function.range.start) {
                    let range = function.range.clone();
                    let text = self.cut(range.clone(), first);
                    // It stays in its line, which an error can name.
                    let line = lines_of(&self.source[..range.start]).len();
                    let missing = line - lines_of(&self.functions).len();
                    self.functions.push_str(&"\n".repeat(missing));
                    self.functions.push_str(&text);
                    let lines = lines_of(&self.source[range.clone()]);
                    self.replace(range, format!("{lines};"));
                }
            }
            Action::Block(list) => self.list(list, inner),
            Action::If(test, yes, no) => {
                self.condition(test);
                self.statement(yes, inner);
                if let Some(no) = no {
                    self.statement(no, inner);
                }
            }
            Action::While(test, body) => {
                self.condition(test);
                self.statement(body, inner);
            }
            Action::DoWhile(body, test) => {
                self.statement(body, inner);
                self.condition(test);
            }
            Action::For(start, test, update, body) => {
                match start {
                    Start::Variables(list) => self.variables(list),
                    Start::Expression(value) => self.unused(value),
                    Start::None => {}
                }
                test.iter().for_each(|test| self.condition(test));
                update.iter().for_each(|update| self.unused(update));
                self.statement(body, inner);
            }
            Action::Variables(list) => self.variables(list),
            Action::Return(value) => {
                let range = statement.range.clone();
                let value_range = value.as_ref().map(|value| value.range.clone());
                if let Some(number) = self.leave {
                    let start = value_range.as_ref().map_or(range.end, |value| value.start);
                    let lines = lines_of(&self.source[range.start..start]);
                    self.replace(range.start..start, format!("{{{RETURN}{number}=({lines}"));
                }
                if let Some(value) = value {
                    self.expression(value, self.returned);
                }
                if let Some(number) = self.leave {
                    let end = value_range.as_ref().map_or(range.end, |value| value.end);
                    let lines = lines_of(&self.source[end..range.end]);
                    let nothing = if value.is_none() { "void 0" } else { "" };
                    let text = format!("{nothing});break {FINALLY}{number};}}{lines}");
                    self.replace(end..range.end, text);
                }
            }
            Action::Switch(value, cases) => {
                self.expression(value, switched(cases));
                for (test, list) in cases {
                    test.iter()
                        .for_each(|test| self.expression(test, Goal::Stored));
                    self.list(list, inner);
                }
            }
            Action::ForIn(head) => self.for_in(statement, head, inner),
            Action::Try(block, clauses, last) => {
                self.attempt(statement, (block, clauses, last.as_deref()), inner);
            }
            Action::Empty => {
                // `debugger` has no effect, but the engine takes it for a
                // statement with a value.
                let start = statement.range.start;
                let end = start + "debugger".len();
                let text = &self.source[statement.range.clone()];
                if text.starts_with("debugger") {
                    self.replace(start..end, if text.ends_with(';') { "" } else { ";" });
                }
            }
            _ => children(Node::Statement(statement), &mut |child| match child {
                Node::Statement(child) => self.statement(child, inner),
                Node::Expression(child) => self.expression(child, Goal::Stored),
            }),
        }
    }

    fn variables(&mut self, list: &'t [Variable]) {
        for variable in list {
            if let Some(value) = &variable.value {
                let goal = if self.types.is_local(&variable.name, self.place) {
                    self.kept(&variable.name, value)
                } else {
                    Goal::Passed
                };
                self.expression(value, goal);
            }
        }
    }

    /// Where the value of an assignment goes if nothing but the variable gets it.
    fn kept(&self, name: &str, value: &Expression) -> Goal {
        if !self.names.can_skip_effects(value) {
            // The variable holds whatever it likes if nothing reads it.
            return Goal::Stored;
        }
        match self.types.is_read(name, self.place, &self.after) {
            Some(true) => Goal::Stored,
            Some(false) => Goal::Unused,
            None => Goal::StoredOrUnused,
        }
    }

    /// The engine loses an exception or the value of a `return` on the way out
    /// of a statement if the block `finally` catches another exception.
    ///
    /// For exceptions, `try a catch (e) b finally c` becomes
    /// `try {try a catch (e) b} finally c`, where that doesn't happen.
    ///
    /// For `return x` in `a` or `b`, the whole statement `t` becomes
    /// `after: {let r; f: {t; break after;} return r;}`, and `return x` becomes
    /// `{r = (x); break f;}`. In a block `c` that itself has a `return`, which a
    /// `break` can cancel, `r` is kept: `{let k = r; c r = k;}`.
    fn attempt(
        &mut self,
        statement: &'t Statement,
        (block, clauses, last): (&'t Statement, &'t [Catch], Option<&'t Statement>),
        inner: Place,
    ) {
        let range = statement.range.clone();
        let returns = |part| finds(part, &|action| matches!(action, Action::Return(_)));
        let catches = |part| finds(part, &|action| matches!(action, Action::Try(..)));
        let leave = self.leave.is_none()
            && last.is_some_and(catches)
            && (returns(block) || clauses.iter().any(|clause| returns(&clause.block)));
        let number = range.start;
        if leave {
            self.leave = Some(number);
            self.insert(
                number,
                format!("{AFTER}{number}:{{let {RETURN}{number};{FINALLY}{number}:{{"),
            );
        }
        let split = last.is_some() && !clauses.is_empty();
        if split {
            self.insert(range.start, "try{");
        }
        let returned = self.returned;
        if let Some(last) = last.filter(|_| returned != Goal::Unused) {
            self.returned = match self.is_idle(last) {
                // The way through `last` leads to another place.
                _ if flow(last).never_ends => Goal::Unused,
                Some(true) => returned,
                Some(false) => Goal::Stored,
                None if returned == Goal::Stored => returned,
                None => Goal::Unknown,
            };
        }
        self.statement(block, inner);
        if clauses.iter().any(|clause| clause.guard.is_some()) {
            self.clauses(clauses, inner);
        } else {
            for clause in clauses {
                self.statement(&clause.block, inner);
            }
        }
        if let (true, Some(clause)) = (split, clauses.last()) {
            self.insert(clause.block.range.end, "}");
        }
        if leave {
            self.leave = None;
        }
        self.returned = returned;
        if let Some(last) = last {
            let kept = self.leave.filter(|_| returns(last));
            if let Some(leave) = kept {
                self.insert(
                    last.range.start,
                    format!("{{let {KEPT}{number}={RETURN}{leave};"),
                );
            }
            self.statement(last, inner);
            if let Some(leave) = kept {
                self.insert(last.range.end, format!("{RETURN}{leave}={KEPT}{number};}}"));
            }
        }
        if leave {
            self.insert(
                range.end,
                format!("break {AFTER}{number};}}return {RETURN}{number};}}"),
            );
        }
    }

    /// Whether a block `finally` has no effect that Nashorn sees. The value of a
    /// `return` waits in a variable while any other one runs.
    fn is_idle(&self, last: &Statement) -> Option<bool> {
        let Action::Block(list) = &last.kind else {
            return Some(false);
        };
        let mut idle = Some(true);
        for statement in list {
            match &statement.kind {
                Action::Empty if self.source[statement.range.clone()].starts_with(';') => {}
                Action::Labelled(..) => idle = None,
                Action::If(test, ..) if folded(test).is_some() => idle = None,
                _ => return Some(false),
            }
        }
        idle
    }

    /// `for (x in y) z` becomes
    /// `for (let k = keys((y)), i = 0; i < k.length; ) { x = k[i++]; z }`.
    /// The engine loses count of its own iterators when a loop inside of
    /// another one ends with a labelled `break`.
    fn for_in(&mut self, statement: &'t Statement, head: &'t ForIn, inner: Place) {
        let number = statement.range.start;
        let (keys, index) = (format!("{LOOP}{number}"), format!("{INDEX}{number}"));
        let mut first = String::new();
        let target = match &head.target {
            Start::Variables(list) => {
                let variable = &list[0];
                if let Some(value) = &variable.value {
                    first = format!("{}=({}),", variable.name, self.moved(value));
                }
                format!("var {}", variable.name)
            }
            Start::Expression(target) => self.moved(target),
            Start::None => String::new(),
        };
        let gap = |range: Range<usize>| lines_of(&self.source[range]);
        let (object, body) = (&head.object.range, &head.body.range);
        let before = gap(statement.range.start..object.start);
        let after = gap(object.end..body.start);
        let function = if head.each { VALUES } else { KEYS };
        self.replace(
            statement.range.start..object.start,
            format!("for{before}(let {keys}=({first}{function}(("),
        );
        self.expression(&head.object, Goal::Stored);
        self.replace(
            object.end..body.start,
            format!("))),{index}=0;{index}<{keys}.length;){after}{{{target}={keys}[{index}++];"),
        );
        self.statement(&head.body, inner);
        self.insert(body.end, "}");
    }

    /// `catch (a if x) {A} catch (b) {B}` becomes
    /// `catch (a) { if (x) {A} else { let b = a; {B} } }`.
    fn clauses(&mut self, clauses: &'t [Catch], inner: Place) {
        let first = clauses[0].name.as_str();
        for (index, clause) in clauses.iter().enumerate() {
            let name = clause.name.as_str();
            let mut head = if index == 0 {
                format!("catch ({name}) {{")
            } else if name == first {
                " else {".to_owned()
            } else {
                format!(" else {{let {name}={first};")
            };
            if let Some(guard) = &clause.guard {
                let before = lines_of(&self.source[clause.head.start..guard.range.start]);
                let after = lines_of(&self.source[guard.range.end..clause.head.end]);
                let guard = self.moved(guard);
                head.push_str(&format!("{before}if ({guard}){after}"));
            } else {
                head.push_str(&lines_of(&self.source[clause.head.clone()]));
            }
            self.replace(clause.head.clone(), head);
            self.statement(&clause.block, inner);
        }
        if let Some(last) = clauses.last() {
            let rest = if last.guard.is_some() {
                format!(" else throw {first};")
            } else {
                String::new()
            };
            self.insert(last.block.range.end, rest + &"}".repeat(clauses.len()));
        }
    }

    fn function(&mut self, function: &'t Function) {
        let outside = self.place.replace(function.range.start);
        let leave = self.leave.take();
        let returned = std::mem::replace(&mut self.returned, Goal::Passed);
        let after = std::mem::take(&mut self.after);
        match &function.body {
            Body::Block(list) => self.list(list, Place::Function),
            Body::Value(value) => {
                self.insert(value.range.start, "{return (");
                self.expression(value, Goal::Passed);
                self.insert(value.range.end, ");}");
            }
        }
        self.leave = leave;
        self.returned = returned;
        self.after = after;
        self.place = outside;
    }

    /// An expression whose value nothing uses.
    fn unused(&mut self, expression: &'t Expression) {
        match &expression.kind {
            Kind::Update(target) if matches!(target.kind, Kind::Name(_)) => {}
            _ => self.expression(expression, Goal::Unused),
        }
    }

    /// An expression whose value is only tested. Nashorn takes the value of
    /// `-x` and `+x` for a 32-bit integer there, so 0.5 is false.
    fn condition(&mut self, expression: &'t Expression) {
        match &expression.kind {
            Kind::Unary("+" | "-", operand) if !is_literal(operand) => {
                self.insert(expression.range.start, "~~(");
                self.enter(EXPRESSION);
                self.operand(operand, Reading::Integer, Goal::Integer);
                self.added -= EXPRESSION;
                self.insert(expression.range.end, ")");
            }
            Kind::Unary("!", operand) => self.condition(operand),
            Kind::Binary("&&" | "||", left, right) => {
                self.condition(left);
                self.condition(right);
            }
            Kind::Conditional(parts) => match self.chosen(parts) {
                Some(part) => self.condition(part),
                None => parts.iter().for_each(|part| self.condition(part)),
            },
            Kind::Comma(items) => {
                if let Some((last, items)) = items.split_last() {
                    items.iter().for_each(|item| self.unused(item));
                    self.condition(last);
                }
            }
            _ => self.expression(expression, Goal::Passed),
        }
    }

    /// The part of `a ? b : c` that Nashorn puts in its place if `a` is a
    /// constant. The rest never runs.
    fn chosen(&mut self, parts: &'t [Expression; 3]) -> Option<&'t Expression> {
        let chosen = taken(parts)?;
        let repeats = std::mem::replace(&mut self.repeats, false);
        for part in parts {
            if !std::ptr::eq(part, chosen) {
                self.expression(part, Goal::Stored);
            }
        }
        self.repeats = repeats;
        Some(chosen)
    }

    /// An operand that an operator converts to a number, with the reading of
    /// `&&` and `||` in it.
    fn operand(&mut self, operand: &'t Expression, reading: Reading, goal: Goal) {
        match &operand.kind {
            Kind::Binary("&&" | "||", ..) if reading != Reading::Value => {
                self.part(operand, reading, goal.inside());
            }
            Kind::Unary("+" | "-", operand)
                if reading == Reading::Signed
                    || matches!(reading, Reading::Either | Reading::Open)
                        && goal.inside() == Goal::StoredOrInteger =>
            {
                self.operand(operand, Reading::Signed, goal);
            }
            Kind::Conditional(parts) => match self.chosen(parts) {
                Some(part) => self.operand(part, reading, goal),
                None => {
                    let [test, yes, no] = &**parts;
                    self.once(test, |own| own.condition(test));
                    let goal = goal.inside();
                    self.operand(yes, reading, goal);
                    self.operand(no, reading, goal);
                }
            },
            Kind::Comma(items) => {
                if let Some((last, items)) = items.split_last() {
                    for item in items {
                        self.once(item, |own| own.unused(item));
                    }
                    self.operand(last, reading, goal);
                }
            }
            _ => self.once(operand, |own| own.expression(operand, goal)),
        }
    }

    /// Change an expression that doesn't depend on the reading. If something in
    /// the operand has an effect, the other reading takes the same value.
    fn once(&mut self, value: &'t Expression, change: impl FnOnce(&mut Self)) {
        let repeats = std::mem::replace(&mut self.repeats, false);
        if repeats && !is_literal(value) {
            self.parts += 1;
            let quiet = self.names.is_quiet(value);
            let before = format!("{PART}({},()=>(", self.parts);
            self.insert(value.range.start, before);
            self.enter(FUNCTION);
            change(self);
            self.added -= FUNCTION;
            self.insert(value.range.end, format!("),{quiet},\"same\")"));
        } else {
            change(self);
        }
        self.repeats = repeats;
    }

    /// A part of `a || b` that is converted before the test. The conversion
    /// to an integer also concerns a calculation in it.
    fn part(&mut self, value: &'t Expression, reading: Reading, goal: Goal) {
        match &value.kind {
            Kind::Binary("&&" | "||", left, right) => {
                self.part(left, reading, goal);
                self.part(right, reading, goal);
                return;
            }
            Kind::Conditional(parts) => {
                if let Some(part) = self.chosen(parts) {
                    self.part(part, reading, goal);
                    return;
                }
                let [test, yes, no] = &**parts;
                self.once(test, |own| own.condition(test));
                self.part(yes, reading, goal);
                self.part(no, reading, goal);
                return;
            }
            Kind::Comma(items) => {
                if let Some((last, items)) = items.split_last() {
                    for item in items {
                        self.once(item, |own| own.unused(item));
                    }
                    self.part(last, reading, goal);
                }
                return;
            }
            _ => {}
        }
        let number = || self.types.is_number(value, self.place) == Some(true);
        let (before, after) = match reading {
            Reading::Number if !number() => ("+(".to_owned(), ")".to_owned()),
            Reading::Integer if !is_integer(value) => ("~~(".to_owned(), ")".to_owned()),
            Reading::Either | Reading::Open | Reading::Signed => {
                self.parts += 1;
                let quiet = self.names.is_quiet(value);
                let kind = if reading == Reading::Signed {
                    "number"
                } else {
                    ""
                };
                (
                    format!("{PART}({},()=>(", self.parts),
                    format!("),{quiet},\"{kind}\")"),
                )
            }
            _ => (String::new(), String::new()),
        };
        self.insert(value.range.start, before);
        self.enter(EXPRESSION);
        let repeats = std::mem::replace(&mut self.repeats, false);
        self.expression(value, goal);
        self.repeats = repeats;
        self.added -= EXPRESSION;
        self.insert(value.range.end, after);
    }

    /// An operator with two operands. `assigned` tells that the result
    /// replaces the first one.
    fn binary(
        &mut self,
        operator: &'static str,
        operands: [&'t Expression; 2],
        goal: Goal,
        assigned: bool,
    ) {
        let [left, right] = operands;
        let readings =
            [(left, right, true), (right, left, false)].map(|(operand, other, first)| {
                self.types
                    .reading(operator, [operand, other], first, goal, self.place)
            });
        let goals = self.goals(operator, operands, readings);
        if (0..2).any(|index| is_doubtful(operands[index], readings[index], operator)) {
            self.either(operator, operands, readings, goals, assigned);
            return;
        }
        // The engine reads a local variable only when it calculates, and the
        // second operand can have changed it by then.
        if !assigned && matches!(&left.kind, Kind::Name(name) if assigns(right, name)) {
            let start = left.range.start;
            self.insert(start, self.separator(start).to_owned() + "(");
            self.insert(left.range.end, ")");
        }
        self.operand(left, readings[0], goals[0]);
        let divides = operator == "%" && !matches!(right.kind, Kind::Constant(_));
        if divides {
            self.insert(right.range.start, format!("{DIVISOR}("));
            self.enter(EXPRESSION);
        }
        self.operand(right, readings[1], goals[1]);
        if divides {
            self.added -= EXPRESSION;
            self.insert(right.range.end, ")");
        }
    }

    /// Where the results of the operands go.
    fn goals(
        &self,
        operator: &str,
        [left, right]: [&Expression; 2],
        readings: [Reading; 2],
    ) -> [Goal; 2] {
        if is_bitwise(operator) {
            return readings.map(|reading| match reading {
                Reading::Integer => Goal::Integer,
                Reading::Either | Reading::Open => Goal::PassedOrInteger,
                _ => Goal::Passed,
            });
        }
        // An operand is stored as a number if the other one is a number as well.
        // Before `<` the first one always is.
        let beside = |other| match self.types.is_number(other, self.place) {
            Some(true) => Goal::Stored,
            Some(false) => Goal::Passed,
            None => Goal::Unknown,
        };
        match operator {
            "==" | "!=" | "===" | "!==" => [beside(right), beside(left)],
            "<" | ">" | "<=" | ">=" => [Goal::Stored, beside(left)],
            _ => [Goal::Stored; 2],
        }
    }

    /// `(a || b) < c` becomes a call that gets
    /// `p => (p(1, () => a) || p(2, () => b))` and `() => c`. It compares the
    /// results of the readings that are possible, see `choice`.
    fn either(
        &mut self,
        operator: &str,
        [left, right]: [&'t Expression; 2],
        readings: [Reading; 2],
        goals: [Goal; 2],
        assigned: bool,
    ) {
        let doubtful = [(left, readings[0]), (right, readings[1])]
            .map(|(operand, reading)| is_doubtful(operand, reading, operator));
        let letters = |index: usize| match readings[index] {
            _ if !doubtful[index] => "",
            Reading::Open if is_bitwise(operator) => "VI!",
            Reading::Open => "VN!",
            _ if is_bitwise(operator) => "VI",
            _ => "VN",
        };
        let (first, second) = (letters(0), letters(1));
        let start = |doubtful| match doubtful {
            true => format!("{PART}=>("),
            false => "()=>(".to_owned(),
        };
        let call = format!(
            "{EITHER}(\"{operator}\",\"{first}\",\"{second}\",{}",
            start(doubtful[0])
        );
        let gap = lines_of(&self.source[left.range.end..right.range.start]);
        self.enter(DOUBT);
        if assigned {
            // The target is a variable, which can stand on both sides.
            let target = &self.source[left.range.clone()];
            self.insert(left.range.end, format!("={call}{target}"));
        } else {
            self.insert(left.range.start, call);
            self.repeats = doubtful[0] && !self.names.is_quiet(left);
            self.operand(left, readings[0], goals[0]);
        }
        self.replace(
            left.range.end..right.range.start,
            format!("),{}{gap}", start(doubtful[1])),
        );
        self.repeats = doubtful[1] && !self.names.is_quiet(right);
        self.operand(right, readings[1], goals[1]);
        self.repeats = false;
        self.insert(right.range.end, "))");
        self.added -= DOUBT;
    }

    /// Note that a text around the next expressions needs `cost` KB of the
    /// stack. The caller takes it off behind them.
    fn enter(&mut self, cost: usize) {
        self.added += cost;
        self.most_added = self.most_added.max(self.added);
    }

    /// The operand `a || b` of a sign, if it isn't known whether the result has
    /// to be an integer of 32 bits. Then the parts are such integers as well.
    fn signed(&mut self, operand: &'t Expression) {
        let call = format!("{EITHER}(\"*\",\"VI!\",\"\",{PART}=>(");
        self.insert(operand.range.start, call);
        self.enter(DOUBT);
        self.repeats = !self.names.is_quiet(operand);
        self.operand(operand, Reading::Signed, Goal::StoredOrInteger);
        self.repeats = false;
        self.added -= DOUBT;
        self.insert(operand.range.end, "),()=>1)");
    }

    fn expression(&mut self, expression: &'t Expression, goal: Goal) {
        match &expression.kind {
            Kind::Function(function) => self.function(function),
            Kind::Unary("!", operand) => self.condition(operand),
            Kind::Unary("delete", operand) => match &operand.kind {
                Kind::Index(object, index) => {
                    self.expression(object, Goal::Stored);
                    self.expression(index, Goal::Stored);
                }
                _ => self.expression(operand, Goal::Stored),
            },
            Kind::Unary("+" | "-", operand) => match goal {
                Goal::StoredOrInteger if chooses(operand) => self.signed(operand),
                Goal::Integer => self.operand(operand, Reading::Integer, goal),
                _ => self.operand(operand, Reading::Number, goal),
            },
            Kind::Unary("~", operand) => {
                self.operand(operand, Reading::Integer, Goal::Integer);
            }
            Kind::Unary("void", operand) => self.unused(operand),
            Kind::Binary("&&" | "||", left, right) => {
                self.expression(left, Goal::Stored);
                self.expression(right, goal.last());
            }
            Kind::Binary(operator, left, right) => {
                self.binary(operator, [left, right], goal, false);
            }
            Kind::Assign("=", target, value) => {
                self.expression(target, Goal::Stored);
                let goal = match (goal, &target.kind) {
                    (Goal::Unused, Kind::Name(name)) => self.kept(name, value),
                    (Goal::StoredOrUnused, Kind::Name(name)) => match self.kept(name, value) {
                        Goal::Stored => Goal::Stored,
                        _ => goal,
                    },
                    _ => Goal::Stored,
                };
                self.expression(value, goal);
            }
            Kind::Assign(operator, target, value) => {
                let operator = operator.trim_end_matches('=');
                self.binary(operator, [target, value], Goal::Stored, true);
            }
            Kind::Comma(items) => {
                if let Some((last, items)) = items.split_last() {
                    items.iter().for_each(|item| self.unused(item));
                    self.expression(last, goal);
                }
            }
            // For a local variable, the engine gives the old value without
            // converting it to a number.
            Kind::Update(target) if matches!(target.kind, Kind::Name(_)) => {
                let text = self.source[expression.range.clone()].trim_start_matches('(');
                let before = text.starts_with("++") || text.starts_with("--");
                if !before && self.types.is_number(target, self.place) != Some(true) {
                    let start = expression.range.start;
                    self.insert(start, self.separator(start).to_owned() + "+(");
                    self.insert(expression.range.end, ")");
                }
            }
            Kind::Index(object, index) => {
                self.expression(object, Goal::Stored);
                self.expression(index, Goal::Passed);
            }
            Kind::Conditional(parts) => match self.chosen(parts) {
                Some(part) => self.expression(part, goal),
                None => {
                    let [test, yes, no] = &**parts;
                    self.condition(test);
                    self.expression(yes, goal.last());
                    self.expression(no, goal.last());
                }
            },
            Kind::Call(callee, arguments, inside) => {
                self.expression(callee, Goal::Stored);
                match &callee.kind {
                    Kind::Member(_, name, at) if name == "length" => {
                        self.replace(at.clone(), LENGTH);
                    }
                    Kind::Index(_, index) if is_constant_text(index, "length") => {
                        self.replace(index.range.clone(), format!("\"{LENGTH}\""));
                    }
                    _ => {}
                }
                let evaluates = matches!(&callee.kind, Kind::Name(name) if name == "eval")
                    && !self.names.declared.contains_key("eval")
                    && !arguments.is_empty();
                if evaluates {
                    self.insert(inside.start, format!("{SOURCE}("));
                }
                for argument in arguments {
                    self.expression(argument, Goal::Passed);
                }
                if evaluates {
                    self.insert(inside.end, ")");
                }
            }
            Kind::New(class, arguments) => {
                self.expression(class, Goal::Stored);
                let is_date = matches!(&class.kind, Kind::Name(name) if name == "Date")
                    && !self.names.declared.contains_key("Date");
                // One argument can be a text, which Nashorn reads in its own way.
                // Several are a local time.
                let given = arguments.first().zip(arguments.last());
                let date = given.filter(|_| is_date);
                if let Some((first, _)) = date {
                    self.insert(first.range.start, format!("{DATE}("));
                }
                for argument in arguments {
                    self.expression(argument, Goal::Passed);
                }
                if let Some((_, last)) = date {
                    self.insert(last.range.end, ")");
                }
            }
            Kind::Unary("typeof", operand) => {
                // Only a name that the script defines nowhere is replaced.
                let own = |name: &str| {
                    self.names.declared.contains_key(name)
                        || self.names.assigned.contains(name)
                        || self.names.properties.contains(name)
                };
                match self.names.global_type(operand, &own) {
                    Some(kind) => {
                        let lines = lines_of(&self.source[expression.range.clone()]);
                        let before = self.separator(expression.range.start);
                        let text = format!("{before}({lines}\"{kind}\")");
                        self.replace(expression.range.clone(), text);
                    }
                    None => self.expression(operand, Goal::Stored),
                }
            }
            _ => children(Node::Expression(expression), &mut |child| match child {
                Node::Statement(child) => self.statement(child, Place::FunctionBlock),
                Node::Expression(child) => self.expression(child, Goal::Stored),
            }),
        }
    }
}

/// Whether a statement contains another one of some kind, outside of inner
/// functions.
fn finds(statement: &Statement, wanted: &dyn Fn(&Action) -> bool) -> bool {
    let mut found = wanted(&statement.kind);
    children(Node::Statement(statement), &mut |child| match child {
        Node::Statement(child) if !matches!(child.kind, Action::Function(_)) => {
            found = found || finds(child, wanted);
        }
        _ => {}
    });
    found
}

/// Whether a statement of the script contains an expression statement.
fn has_value(statement: &Statement) -> bool {
    finds(statement, &|action| matches!(action, Action::Expression(_)))
}

/// Whether a statement of the script surely runs an expression statement.
fn replaces_value(statement: &Statement) -> bool {
    match &statement.kind {
        Action::Expression(_) => true,
        Action::Block(list) => {
            let jump = |one: &&Statement| !flow(one).jumps && !flow(one).never_ends;
            list.iter().take_while(jump).any(replaces_value)
        }
        Action::If(_, yes, Some(no)) => replaces_value(yes) && replaces_value(no),
        // For Nashorn, only a constant shows that the body runs.
        Action::DoWhile(inner, test) => {
            truth(test) == Some(false) && !flow(inner).jumps && replaces_value(inner)
        }
        Action::With(_, inner) | Action::Labelled(_, inner) => {
            !flow(inner).jumps && replaces_value(inner)
        }
        _ => false,
    }
}

/// Whether `&&` or `||` decides about the value of an expression.
fn chooses(value: &Expression) -> bool {
    match &value.kind {
        Kind::Binary("&&" | "||", ..) => true,
        Kind::Conditional(parts) => match taken(parts) {
            Some(part) => chooses(part),
            None => parts[1..].iter().any(chooses),
        },
        Kind::Comma(items) => items.last().is_some_and(chooses),
        _ => false,
    }
}

/// The same for an operand of a bit operator, which can also have a sign
/// before the choice.
fn chooses_below_sign(value: &Expression) -> bool {
    match &value.kind {
        Kind::Unary("+" | "-", operand) => chooses_below_sign(operand),
        Kind::Conditional(parts) => match taken(parts) {
            Some(part) => chooses_below_sign(part),
            None => parts[1..].iter().any(chooses_below_sign),
        },
        Kind::Comma(items) => items.last().is_some_and(chooses_below_sign),
        _ => chooses(value),
    }
}

/// Whether the result of an operand depends on the answer to a `reading` that
/// isn't known.
fn is_doubtful(operand: &Expression, reading: Reading, operator: &str) -> bool {
    match reading {
        Reading::Either | Reading::Open if is_bitwise(operator) => chooses_below_sign(operand),
        Reading::Either | Reading::Open => chooses(operand),
        _ => false,
    }
}

/// Whether an expression is a constant integer.
fn is_integer(value: &Expression) -> bool {
    matches!(
        &value.kind,
        Kind::Constant(Constant::Number(number)) if f64::from(*number as i32) == *number
    )
}

/// Whether an expression gives a variable a new value, outside of inner
/// functions.
fn assigns(value: &Expression, name: &str) -> bool {
    let target = match &value.kind {
        Kind::Assign(_, target, _) | Kind::Update(target) => Some(&target.kind),
        Kind::Function(_) => return false,
        _ => None,
    };
    let mut found = matches!(target, Some(Kind::Name(target)) if target == name);
    children(Node::Expression(value), &mut |child| match child {
        Node::Expression(child) if !found => found = assigns(child, name),
        _ => {}
    });
    found
}

/// Add a text behind another. A space keeps the last token of the one apart
/// from the first token of the other, as in `a+(b--)` with a `+` before the
/// parenthesis, or in `return(a||b)<c`.
fn append(output: &mut String, text: &str) {
    let name = |c: char| c.is_alphanumeric() || matches!(c, '$' | '_' | '\\');
    if let (Some(last), Some(first)) = (output.chars().next_back(), text.chars().next()) {
        if last == first && matches!(last, '+' | '-') || name(last) && name(first) {
            output.push(' ');
        }
    }
    output.push_str(text);
}

/// A string at the start of a script, such as "use strict".
fn directive(statement: &Statement) -> bool {
    matches!(
        &statement.kind,
        Action::Expression(Expression { kind: Kind::Constant(Constant::Text(_)), range, .. })
            if range.start == statement.range.start
    )
}
