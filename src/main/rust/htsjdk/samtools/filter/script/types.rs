//! What Nashorn knows of a value before a script runs, as far as a result
//! depends on it.
//!
//! An operator that calculates with `a || b` needs a number. If Nashorn knows
//! beforehand that the calculation uses numbers, it converts `a` before it
//! tests it. Then `"0.0"` and `"."` are false. Otherwise it tests the value
//! itself, and both texts are true. The rules here were found by running
//! scripts. They depend on
//! - the operator,
//! - the type of the other operand, if its form shows the type,
//! - whether the first operand has to wait for the second one,
//! - the place of the operator.
//!
//! The parameters and variables of a function have a type if every assignment
//! and every call gives them the same one. Nashorn follows them more closely.
//! Where that could matter the answer is `Reading::Either`.

use super::{
    constants::{folded, is_literal, taken, truth, Folded, Sort},
    flow::{flow, goes_on, is_last},
    names::Names,
    syntax::{
        children, function_of, Action, Body, Catch, Constant, Expression, Function, Kind, Node,
        Start, Statement, Variable,
    },
};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};

/// The type of a value, as far as the source shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Type {
    Number,
    Boolean,
    /// A constant text.
    Text,
    /// Any other value, or one that only shows itself later.
    Object,
    /// Nothing gives the variable a value.
    Undefined,
    Unknown,
}

/// How an operator takes the parts of `a || b`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reading {
    /// It tests the values.
    Value,
    /// It converts them to numbers and tests these.
    Number,
    /// The same with integers of 32 bits.
    Integer,
    /// This depends on a type that isn't known here.
    Either,
    /// This depends on something that isn't known here, and the types of the
    /// values don't tell it either.
    Open,
    /// It converts them to numbers. Whether these are integers depends on
    /// something that isn't known here.
    Signed,
}

/// Where the result of an operator goes. A difference or a product uses the
/// values as they are if nothing but this result decides about its type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Goal {
    /// Into a variable, a property or another calculation.
    Stored,
    /// To a function as an argument, to its caller, into a condition or into a
    /// variable that isn't local.
    Passed,
    /// Into an operator for integers of 32 bits.
    Integer,
    /// One of the first two, which depends on something that isn't known here.
    Unknown,
    /// The same with `Stored` and `Integer`,
    StoredOrInteger,
    /// and with `Passed` and `Integer`.
    PassedOrInteger,
    /// Nowhere, as in `a - b;`, or into a variable that nothing reads later.
    Unused,
    /// Into a variable, but it isn't known whether something reads it.
    StoredOrUnused,
}
impl Goal {
    /// The goal of the last value in `&&` or `||`, or of a value in `?:`, if no
    /// operator uses it.
    pub(super) fn last(self) -> Self {
        match self {
            Self::Unused | Self::StoredOrUnused => self,
            _ => Self::Stored,
        }
    }

    /// The goal of a value that `?:`, `&&` or `||` chooses for this one.
    pub(super) fn inside(self) -> Self {
        match self {
            Self::Integer => Self::Integer,
            Self::StoredOrInteger | Self::PassedOrInteger => Self::StoredOrInteger,
            _ => Self::Stored,
        }
    }
}

/// An assignment to a variable.
enum Given<'t> {
    Value(&'t Expression),
    /// With the operator `+=`.
    Sum(&'t Expression),
    Type(Type),
    /// The argument of a call, by its number.
    Argument(usize),
}

/// A variable or parameter of a function.
struct Known<'t> {
    given: Vec<Given<'t>>,
    /// Only one function uses it, and only by its name. Otherwise Nashorn
    /// treats it like a property of an object.
    local: bool,
    /// The function can use it before it has got a value. For a parameter this
    /// is a value of its own.
    early: bool,
    /// Where it is read (`true`) or gets a value (`false`), sorted in the end.
    uses: Vec<(usize, bool)>,
    kind: Option<Type>,
}

struct Scope<'t> {
    variables: HashMap<&'t str, Known<'t>>,
    /// The name of the function, if the script only calls it by that name.
    name: Option<&'t str>,
}

/// The arguments of a call, and the function that contains it.
type Call<'t> = (&'t [Expression], Option<usize>);

/// The types of the variables of all functions.
#[derive(Default)]
pub(super) struct Types<'t> {
    /// Each function is known by the place where it starts.
    scopes: HashMap<usize, Scope<'t>>,
    calls: HashMap<&'t str, Vec<Call<'t>>>,
    /// Calls of a function where it is defined.
    direct: HashMap<usize, Call<'t>>,
    /// The variables that hold the functions which are still to be visited.
    named: HashMap<usize, &'t str>,
    /// The functions around the current place.
    around: Vec<usize>,
    /// The number of `with` statements around the current place.
    objects: usize,
    /// Nothing leads to the current place, for example because the condition of
    /// the loop around it is a constant false. Nashorn doesn't count what the
    /// function reads and assigns there.
    idle: bool,
    /// The labels of the current statement.
    labels: Vec<&'t str>,
    /// The variables of the current function that have a value at the current
    /// place in any case, in the order in which they got it.
    filled: Vec<&'t str>,
    is_filled: HashSet<&'t str>,
}

impl<'t> Types<'t> {
    pub(super) fn collect(script: &'t [Statement], names: &Names<'t>) -> Self {
        let mut types = Self::default();
        for statement in script {
            types.visit(Node::Statement(statement), names);
        }
        let scopes = types.scopes.values_mut();
        scopes
            .flat_map(|scope| scope.variables.values_mut())
            .for_each(|variable| variable.uses.sort_unstable());
        types.settle();
        types
    }

    // ------------------------------------------------------------ collection

    fn visit(&mut self, node: Node<'t>, names: &Names<'t>) {
        if let Some(function) = function_of(node) {
            self.function(function, node, names);
            return;
        }
        let done = match node {
            Node::Expression(expression) => self.expression(expression, names),
            Node::Statement(statement) => self.statement(statement, names),
        };
        if !done {
            children(node, &mut |child| self.visit(child, names));
        }
    }

    /// Visit an expression. The answer is false if only its parts matter.
    fn expression(&mut self, expression: &'t Expression, names: &Names<'t>) -> bool {
        match &expression.kind {
            Kind::Name(name) => self.mention(name, expression.range.start),
            Kind::Unary("delete", operand) => {
                if let Kind::Name(name) = &operand.kind {
                    self.mention(name, operand.range.start);
                    // This doesn't read the variable.
                    self.unread(name);
                    return true;
                }
            }
            Kind::Assign(operator, target, value) => {
                let Kind::Name(name) = &target.kind else {
                    return false;
                };
                if *operator != "=" {
                    self.mention(name, target.range.start);
                }
                self.visit(Node::Expression(value), names);
                self.give(
                    name,
                    value.range.end,
                    match *operator {
                        "=" => Given::Value(value),
                        "+=" => Given::Sum(value),
                        _ => Given::Type(Type::Number),
                    },
                );
                return true;
            }
            Kind::Update(target) => {
                if let Kind::Name(name) = &target.kind {
                    self.mention(name, target.range.start);
                    self.give(name, target.range.end, Given::Type(Type::Number));
                }
            }
            Kind::Binary("&&" | "||", left, right) => {
                self.visit(Node::Expression(left), names);
                self.maybe(Node::Expression(right), names);
                return true;
            }
            Kind::Conditional(parts) => {
                let [test, yes, no] = &**parts;
                self.visit(Node::Expression(test), names);
                match truth(test) {
                    // Nashorn drops the other part.
                    Some(truth) => {
                        let (part, other) = if truth { (yes, no) } else { (no, yes) };
                        self.visit(Node::Expression(part), names);
                        self.dropped(Node::Expression(other), true);
                    }
                    None => self.branches([Node::Expression(yes), Node::Expression(no)], names),
                }
                return true;
            }
            Kind::Call(callee, arguments, _) => {
                let call = (arguments.as_slice(), self.around.last().copied());
                match &callee.kind {
                    Kind::Name(name) => self.calls.entry(name).or_default().push(call),
                    _ => {
                        if let Some(start) = nameless(callee) {
                            self.direct.insert(start, call);
                        }
                    }
                }
            }
            _ => {}
        }
        false
    }

    /// Visit a statement. The answer is false if only its parts matter.
    fn statement(&mut self, statement: &'t Statement, names: &Names<'t>) -> bool {
        let labels = std::mem::take(&mut self.labels);
        match &statement.kind {
            Action::Block(list) => self.list(list, false, names),
            Action::If(test, yes, no) => {
                self.visit(Node::Expression(test), names);
                match (truth(test), no) {
                    // Nashorn drops the other part.
                    (Some(true), no) => {
                        self.visit(Node::Statement(yes), names);
                        if let Some(no) = no {
                            self.dropped(Node::Statement(no), true);
                        }
                    }
                    (Some(false), no) => {
                        self.dropped(Node::Statement(yes), true);
                        if let Some(no) = no {
                            self.visit(Node::Statement(no), names);
                        }
                    }
                    (None, Some(no)) => {
                        self.branches([Node::Statement(yes), Node::Statement(no)], names);
                    }
                    (None, None) => self.maybe(Node::Statement(yes), names),
                }
            }
            Action::Variables(list) => self.define(list, names),
            Action::For(start, test, update, inner) => {
                match start {
                    Start::Variables(list) => self.define(list, names),
                    Start::Expression(value) => self.visit(Node::Expression(value), names),
                    Start::None => {}
                }
                self.repeated(test.as_ref(), inner, update.as_ref(), &labels, names);
            }
            Action::ForIn(head) => {
                self.visit(Node::Expression(&head.object), names);
                let before = self.filled.len();
                let start = head.object.range.end;
                match &head.target {
                    Start::Variables(list) => {
                        self.define(list, names);
                        self.give(&list[0].name, start, Given::Type(Type::Object));
                    }
                    Start::Expression(target) => match &target.kind {
                        Kind::Name(name) => self.give(name, start, Given::Type(Type::Object)),
                        _ => self.visit(Node::Expression(target), names),
                    },
                    Start::None => {}
                }
                self.visit(Node::Statement(&head.body), names);
                self.empty(before);
            }
            Action::While(test, inner) => self.repeated(Some(test), inner, None, &labels, names),
            // Nashorn treats the body like that of any other loop, except if a
            // constant shows that it runs once.
            Action::DoWhile(inner, test) => {
                let before = self.filled.len();
                self.jumping(inner, names);
                self.next(test, inner, &labels, names);
                if truth(test) != Some(false) {
                    self.empty(before);
                }
            }
            Action::Labelled(name, inner) => {
                self.labels = labels;
                self.labels.push(name);
                self.jumping(inner, names);
            }
            Action::Switch(value, cases) => {
                self.visit(Node::Expression(value), names);
                let before = self.filled.len();
                for (test, list) in cases {
                    if let Some(test) = test {
                        self.visit(Node::Expression(test), names);
                        self.empty(before);
                    }
                    self.list(list, false, names);
                    self.empty(before);
                }
            }
            Action::Try(block, clauses, last) => {
                self.attempt(block, clauses, last.as_deref(), names);
            }
            Action::With(object, inner) => {
                self.visit(Node::Expression(object), names);
                self.objects += 1;
                self.visit(Node::Statement(inner), names);
                self.objects -= 1;
            }
            _ => return false,
        }
        true
    }

    /// Visit the condition and the body of a loop. Behind the loop, Nashorn
    /// doesn't count what they assign.
    fn repeated(
        &mut self,
        test: Option<&'t Expression>,
        inner: &'t Statement,
        update: Option<&'t Expression>,
        labels: &[&'t str],
        names: &Names<'t>,
    ) {
        let before = self.filled.len();
        if let Some(test) = test {
            self.visit(Node::Expression(test), names);
        }
        let outside = self.idle;
        self.idle |= test.and_then(truth) == Some(false);
        self.maybe(Node::Statement(inner), names);
        if let Some(update) = update {
            self.next(update, inner, labels, names);
        }
        self.idle = outside;
        self.empty(before);
    }

    /// Visit an expression that runs after the body of a loop with some labels.
    fn next(
        &mut self,
        value: &'t Expression,
        inner: &'t Statement,
        labels: &[&'t str],
        names: &Names<'t>,
    ) {
        let outside = self.idle;
        self.idle |= !goes_on(inner, labels);
        self.visit(Node::Expression(value), names);
        self.idle = outside;
    }

    /// Visit something that runs or not.
    fn maybe(&mut self, node: Node<'t>, names: &Names<'t>) {
        let before = self.filled.len();
        self.visit(node, names);
        self.empty(before);
    }

    /// Visit a statement that a `break` or `continue` can end.
    fn jumping(&mut self, inner: &'t Statement, names: &Names<'t>) {
        if flow(inner).jumps {
            self.maybe(Node::Statement(inner), names);
        } else {
            self.visit(Node::Statement(inner), names);
        }
    }

    /// Visit two parts, of which only one runs. What it assigns is no value for
    /// the other one.
    fn branches(&mut self, parts: [Node<'t>; 2], names: &Names<'t>) {
        let before = self.filled.len();
        let filled = parts.map(|part| {
            self.visit(part, names);
            let filled = self.empty(before);
            let ended = matches!(part, Node::Statement(statement) if flow(statement).never_ends);
            (!ended).then_some(filled)
        });
        self.fill_common(filled);
    }

    /// After one of several parts a variable has a value if each of them gives
    /// it one. `None` stands for a part that nothing comes after.
    fn fill_common(&mut self, parts: impl IntoIterator<Item = Option<Vec<&'t str>>>) {
        let mut parts = parts.into_iter().flatten();
        let first = parts.next().unwrap_or_default();
        let others: Vec<HashSet<_>> = parts.map(|part| part.into_iter().collect()).collect();
        for name in first {
            if others.iter().all(|part| part.contains(name)) {
                self.fill(name);
            }
        }
    }

    fn fill(&mut self, name: &'t str) {
        if self.is_filled.insert(name) {
            self.filled.push(name);
        }
    }

    /// Forget which variables have got a value since there were `count`.
    fn empty(&mut self, count: usize) -> Vec<&'t str> {
        let names = self.filled.split_off(count.min(self.filled.len()));
        for name in &names {
            self.is_filled.remove(name);
        }
        names
    }

    fn attempt(
        &mut self,
        block: &'t Statement,
        clauses: &'t [Catch],
        last: Option<&'t Statement>,
        names: &Names<'t>,
    ) {
        let before = self.filled.len();
        self.visit(Node::Statement(block), names);
        let filled = self.empty(before);
        let mut parts = vec![(!flow(block).never_ends).then_some(filled)];
        for clause in clauses {
            let start = clause.head.start;
            self.give(&clause.name, start, Given::Type(Type::Object));
            if let Some(guard) = &clause.guard {
                self.visit(Node::Expression(guard), names);
            }
            self.visit(Node::Statement(&clause.block), names);
            let mut filled = self.empty(before);
            filled.retain(|name| *name != clause.name);
            parts.push((!flow(&clause.block).never_ends).then_some(filled));
        }
        if let Some(last) = last {
            self.visit(Node::Statement(last), names);
        }
        self.fill_common(parts);
    }

    fn define(&mut self, list: &'t [Variable], names: &Names<'t>) {
        for variable in list {
            if self.objects > 0 {
                self.share(&variable.name);
            }
            let Some(value) = &variable.value else {
                continue;
            };
            if let Some(start) = nameless(value) {
                if names.is_only_called(&variable.name) {
                    self.named.insert(start, &variable.name);
                }
            }
            self.visit(Node::Expression(value), names);
            self.give(&variable.name, value.range.end, Given::Value(value));
        }
    }

    /// Look at code that never runs. Nashorn only notices there whether it uses
    /// `eval` or, in the function itself, `arguments`.
    fn dropped(&mut self, node: Node<'t>, own: bool) {
        if let Node::Expression(value) = node {
            match &value.kind {
                Kind::Call(callee, ..) => {
                    if matches!(&callee.kind, Kind::Name(name) if name == "eval") {
                        self.mention("eval", value.range.start);
                    }
                }
                Kind::Name(name) if own && name == "arguments" => {
                    self.mention(name, value.range.start);
                }
                _ => {}
            }
        }
        let own = own && function_of(node).is_none();
        children(node, &mut |child| self.dropped(child, own));
    }

    /// Statements that run in this order. `whole` tells whether they are the
    /// body of a function.
    fn list(&mut self, list: &'t [Statement], whole: bool, names: &Names<'t>) {
        let mut ended = false;
        let outside = self.idle;
        for statement in list {
            let function = matches!(statement.kind, Action::Function(_));
            if ended && !(function && whole) {
                self.dropped(Node::Statement(statement), true);
                continue;
            }
            ended |= is_last(statement);
            if !whole {
                self.declare(statement);
            }
            self.visit(Node::Statement(statement), names);
            self.idle |= flow(statement).never_ends;
        }
        self.idle = outside;
    }

    fn function(&mut self, function: &'t Function, node: Node<'t>, names: &Names<'t>) {
        let start = function.range.start;
        let new = |given| Known {
            given,
            local: true,
            early: false,
            uses: Vec::new(),
            kind: None,
        };
        let mut variables: HashMap<&str, Known<'_>> = HashMap::new();
        for (index, name) in function.parameters.iter().enumerate() {
            variables.insert(name, new(vec![Given::Argument(index)]));
        }
        if let Body::Block(list) = &function.body {
            for statement in list {
                own_variables(Node::Statement(statement), &mut |name| {
                    variables.entry(name).or_insert_with(|| new(Vec::new()));
                });
            }
        }
        // A variable that holds the function has given it a name already.
        let name = match (node, &function.name) {
            (Node::Statement(_), Some(name)) if names.is_only_called(name) => Some(name.as_str()),
            _ => self.named.remove(&start),
        };
        self.scopes.insert(start, Scope { variables, name });
        self.around.push(start);
        let objects = std::mem::take(&mut self.objects);
        let idle = std::mem::take(&mut self.idle);
        let filled = std::mem::take(&mut self.filled);
        let is_filled = std::mem::take(&mut self.is_filled);
        match &function.body {
            Body::Block(list) => {
                list.iter().for_each(|statement| self.declare(statement));
                self.list(list, true, names);
            }
            Body::Value(value) => self.visit(Node::Expression(value), names),
        }
        self.objects = objects;
        self.idle = idle;
        self.filled = filled;
        self.is_filled = is_filled;
        self.around.pop();
    }

    /// A function gets its name where the block starts that contains it.
    fn declare(&mut self, statement: &'t Statement) {
        if let Action::Function(function) = &statement.kind {
            if let Some(name) = &function.name {
                self.give(name, statement.range.start, Given::Type(Type::Object));
            }
        }
    }

    fn mention(&mut self, name: &'t str, position: usize) {
        match name {
            "eval" => {
                // The text can use every variable around it.
                for start in &self.around {
                    if let Some(scope) = self.scopes.get_mut(start) {
                        let variables = scope.variables.values_mut();
                        variables.for_each(|variable| variable.local = false);
                    }
                }
            }
            "arguments" => {
                if let Some(scope) = self.around.last().and_then(|at| self.scopes.get_mut(at)) {
                    for variable in scope.variables.values_mut() {
                        let given = variable.given.first();
                        variable.local &= !matches!(given, Some(Given::Argument(_)));
                    }
                }
            }
            _ => {}
        }
        for (level, start) in self.around.iter().rev().enumerate() {
            let scope = self.scopes.get_mut(start);
            if let Some(variable) = scope.and_then(|scope| scope.variables.get_mut(name)) {
                variable.local &= level == 0 && self.objects == 0;
                if !self.idle {
                    variable.early |= !self.is_filled.contains(name);
                    variable.uses.push((position, true));
                }
                break;
            }
        }
    }

    /// Nashorn treats a variable that is declared inside of `with` like a
    /// property of an object.
    fn share(&mut self, name: &str) {
        let scope = self.around.last().and_then(|at| self.scopes.get_mut(at));
        if let Some(variable) = scope.and_then(|scope| scope.variables.get_mut(name)) {
            variable.local = false;
        }
    }

    fn unread(&mut self, name: &str) {
        if self.idle {
            return;
        }
        let scope = self.around.last().and_then(|at| self.scopes.get_mut(at));
        let variable = scope.and_then(|scope| scope.variables.get_mut(name));
        if let Some((_, read)) = variable.and_then(|variable| variable.uses.last_mut()) {
            *read = false;
        }
    }

    fn give(&mut self, name: &'t str, position: usize, given: Given<'t>) {
        for (level, start) in self.around.iter().rev().enumerate() {
            let scope = self.scopes.get_mut(start);
            if let Some(variable) = scope.and_then(|scope| scope.variables.get_mut(name)) {
                variable.local &= level == 0 && self.objects == 0;
                if !self.idle {
                    variable.given.push(given);
                    variable.uses.push((position, false));
                    if level == 0 {
                        self.fill(name);
                    }
                }
                break;
            }
        }
    }

    // ----------------------------------------------------------------- types

    /// Find the types of all variables. One can depend on others, also on
    /// itself.
    fn settle(&mut self) {
        let scopes = self.scopes.values_mut();
        for variable in scopes.flat_map(|scope| scope.variables.values_mut()) {
            if variable.given.is_empty() {
                variable.kind = Some(Type::Undefined);
            }
        }
        loop {
            let mut found = Vec::new();
            for (start, scope) in &self.scopes {
                for (name, variable) in &scope.variables {
                    if variable.given.is_empty() {
                        continue;
                    }
                    let mut kind = None;
                    let argument = matches!(variable.given.first(), Some(Given::Argument(_)));
                    // Nothing uses an argument that is replaced at once.
                    let skipped = usize::from(argument && !variable.early);
                    for given in variable.given.iter().skip(skipped) {
                        for given in self.given(*start, scope, name, given) {
                            kind = joined(kind, given);
                        }
                    }
                    // Nashorn knows where a variable has no value so far.
                    if variable.early && !argument {
                        kind = Some(Type::Unknown);
                    }
                    let kind = raised(variable.kind, kind);
                    if kind != variable.kind {
                        found.push((*start, *name, kind));
                    }
                }
            }
            if found.is_empty() {
                // The others only depend on themselves.
                let scopes = self.scopes.values_mut();
                let mut open = scopes
                    .flat_map(|scope| scope.variables.values_mut())
                    .filter(|variable| variable.kind.is_none())
                    .peekable();
                if open.peek().is_none() {
                    break;
                }
                open.for_each(|variable| variable.kind = Some(Type::Unknown));
            }
            for (start, name, kind) in found {
                let scope = self.scopes.get_mut(&start);
                if let Some(variable) = scope.and_then(|scope| scope.variables.get_mut(name)) {
                    variable.kind = kind;
                }
            }
        }
    }

    /// The types that an assignment can give to a variable.
    fn given(
        &self,
        start: usize,
        scope: &Scope<'t>,
        name: &str,
        given: &Given<'t>,
    ) -> Vec<Option<Type>> {
        let place = Some(start);
        let kinds = match given {
            Given::Type(kind) => vec![Some(*kind)],
            Given::Value(value) => vec![self.kind(value, place)],
            Given::Sum(value) => {
                vec![sum(self.kind_of_name(name, place), self.kind(value, place))]
            }
            Given::Argument(index) => {
                let argument = |(arguments, place): &Call<'t>| match arguments.get(*index) {
                    Some(value) => self.kind(value, *place),
                    None => Some(Type::Object),
                };
                let calls = scope.name.and_then(|name| self.calls.get(name));
                match (self.direct.get(&start), calls) {
                    (Some(call), _) => vec![argument(call)],
                    (None, Some(calls)) => calls.iter().map(argument).collect(),
                    (None, None) => vec![Some(Type::Unknown)],
                }
            }
        };
        // Nashorn doesn't remember that the value of a variable is a text.
        let keep = |kind| match kind {
            Type::Text => Type::Object,
            kind => kind,
        };
        kinds.into_iter().map(|kind| kind.map(keep)).collect()
    }

    fn kind_of_name(&self, name: &str, place: Option<usize>) -> Option<Type> {
        match self.local(name, place) {
            Some(variable) => variable.kind,
            None => Some(Type::Object),
        }
    }

    fn local(&self, name: &str, place: Option<usize>) -> Option<&Known<'t>> {
        let variable = self.scopes.get(&place?)?.variables.get(name)?;
        variable.local.then_some(variable)
    }

    /// Whether a function keeps a variable for itself.
    pub(super) fn is_local(&self, name: &str, place: Option<usize>) -> bool {
        self.local(name, place).is_some()
    }

    /// Whether something reads a variable of the function at `place` after it
    /// has got a value. `after` are the parts of the source that surely run
    /// next. `None` if there are only other places that read it.
    pub(super) fn is_read(
        &self,
        name: &str,
        place: Option<usize>,
        after: &[Range<usize>],
    ) -> Option<bool> {
        let Some(variable) = self.local(name, place) else {
            return Some(true);
        };
        if variable.uses.iter().all(|(_, read)| !read) {
            return Some(false);
        }
        let next = after.iter().rev().find_map(|part| {
            let index = variable.uses.partition_point(|(at, _)| *at < part.start);
            variable.uses.get(index).filter(|(at, _)| *at < part.end)
        });
        next.is_some_and(|(_, read)| *read).then_some(true)
    }

    /// The type of an expression in the function that starts at `place`.
    /// `None` means that it depends on a variable without a type so far.
    fn kind(&self, value: &Expression, place: Option<usize>) -> Option<Type> {
        let kind = |value| self.kind(value, place);
        Some(match &value.kind {
            Kind::Constant(Constant::Number(_) | Constant::Fraction(_)) | Kind::Update(_) => {
                Type::Number
            }
            Kind::Constant(Constant::Boolean(_)) | Kind::Unary("!" | "delete", _) => Type::Boolean,
            Kind::Constant(Constant::Text(_)) => Type::Text,
            Kind::Unary("typeof", _) => Type::Object,
            Kind::Unary("void", _) => Type::Undefined,
            Kind::Unary(..) => Type::Number,
            Kind::Name(name) => return self.kind_of_name(name, place),
            Kind::Binary("+", left, right) => match value.sort {
                Some(Sort::Text) => Type::Text,
                Some(_) => Type::Number,
                None => return sum(kind(left), kind(right)),
            },
            Kind::Binary("&&" | "||", left, right) => return either(kind(left), kind(right)),
            Kind::Binary(
                "<" | ">" | "<=" | ">=" | "==" | "!=" | "===" | "!==" | "in" | "instanceof",
                ..,
            ) => Type::Boolean,
            Kind::Binary(..) => Type::Number,
            Kind::Conditional(parts) => {
                return match taken(parts) {
                    Some(part) => kind(part),
                    None => either(kind(&parts[1]), kind(&parts[2])),
                };
            }
            Kind::Comma(items) => return items.last().and_then(kind),
            Kind::Assign("=", _, value) => return kind(value),
            Kind::Assign("+=", target, value) => return sum(kind(target), kind(value)),
            Kind::Assign(..) => Type::Number,
            _ => Type::Object,
        })
    }

    /// Whether an operator can convert its first operand before it looks at
    /// this second one, `None` if that isn't known, and the type of the second
    /// one. This is one pass over a chain of any length.
    fn ready(&self, value: &Expression, place: Option<usize>) -> (Option<bool>, Option<Type>) {
        let operand = |value: &Expression| {
            let (ready, kind) = self.ready(value, place);
            let ready = match kind.unwrap_or(Type::Object) {
                Type::Number | Type::Boolean => ready,
                Type::Text if is_constant(value) => ready,
                Type::Unknown if ready != Some(false) => None,
                _ => Some(false),
            };
            (ready, kind)
        };
        let ready = match &value.kind {
            _ if is_literal(value) => Some(true),
            Kind::This => Some(true),
            Kind::Name(name) => Some(self.is_local(name, place)),
            Kind::Unary("void", value) => self.ready(value, place).0,
            Kind::Unary("+" | "-" | "~" | "!", value) | Kind::Update(value) => operand(value).0,
            Kind::Binary(operator, left, right) if is_arithmetic(operator) => {
                let (left, right) = (operand(left), operand(right));
                let kind = match *operator {
                    "+" => sum(left.1, right.1),
                    _ => Some(Type::Number),
                };
                return (both(left.0, right.0), kind);
            }
            Kind::Assign("=", target, value) => {
                let (ready, kind) = self.ready(value, place);
                return (both(self.ready(target, place).0, ready), kind);
            }
            Kind::Assign(_, target, value) => both(operand(target).0, operand(value).0),
            Kind::Conditional(parts) => match taken(parts) {
                Some(part) => return self.ready(part, place),
                None => Some(false),
            },
            _ => Some(false),
        };
        (ready, self.kind(value, place))
    }

    /// How an operator takes `operand`, which contains `&&` or `||`. `first`
    /// tells whether it stands before the other operand.
    pub(super) fn reading(
        &self,
        operator: &str,
        [operand, other]: [&Expression; 2],
        first: bool,
        goal: Goal,
        place: Option<usize>,
    ) -> Reading {
        let compares = matches!(operator, "<" | ">" | "<=" | ">=");
        let integer = is_bitwise(operator);
        let calculates = match operator {
            "/" | "%" => true,
            "-" | "*" => matches!(
                goal,
                Goal::Stored | Goal::Unknown | Goal::StoredOrInteger | Goal::StoredOrUnused
            ),
            // This only makes an integer of the other operand.
            "|" | ">>>" if first && matches!(folded(other), Some(Folded::Integer(0))) => false,
            _ => integer,
        };
        if !compares && !calculates {
            return Reading::Value;
        }
        let numeric = match self.kind(other, place) {
            Some(Type::Number | Type::Boolean) => Some(true),
            Some(Type::Text | Type::Undefined) => Some(calculates),
            Some(Type::Object) => Some(false),
            None | Some(Type::Unknown) => None,
        };
        let ready = first.then(|| self.ready(other, place).0).flatten();
        let converts = match (first, compares) {
            (false, _) => numeric,
            (true, true) => both(ready, numeric),
            (true, false) => match (ready, self.kind(operand, place)) {
                (_, Some(Type::Number)) if integer => Some(true),
                (_, Some(Type::Text)) => Some(true),
                (Some(false), Some(Type::Unknown)) if integer => None,
                (ready, _) => ready,
            },
        };
        match converts {
            Some(true) if integer => Reading::Integer,
            Some(true) if matches!(operator, "-" | "*") && goal != Goal::Stored => Reading::Open,
            Some(true) => Reading::Number,
            Some(false) => Reading::Value,
            // In `a + "1"` the type of `a` decides, and the result is a text.
            None if first && ready.is_none() && numeric.is_some() => Reading::Open,
            None => Reading::Either,
        }
    }

    /// Whether a value is a number or a boolean value, if that is known.
    pub(super) fn is_number(&self, value: &Expression, place: Option<usize>) -> Option<bool> {
        match self.kind(value, place)? {
            Type::Number | Type::Boolean => Some(true),
            Type::Unknown => None,
            Type::Text | Type::Object | Type::Undefined => Some(false),
        }
    }

    pub(super) fn is_boolean(&self, value: &Expression, place: Option<usize>) -> bool {
        self.kind(value, place) == Some(Type::Boolean)
    }
}

/// Where a function expression starts that can't call itself by a name.
fn nameless(value: &Expression) -> Option<usize> {
    match &value.kind {
        Kind::Function(function) if function.name.is_none() => Some(function.range.start),
        _ => None,
    }
}

/// The type of a variable with two assignments.
fn joined(one: Option<Type>, other: Option<Type>) -> Option<Type> {
    match (one, other) {
        (None, kind) | (kind, None) => kind,
        (Some(one), Some(other)) if one == other => Some(one),
        _ => Some(Type::Unknown),
    }
}

/// The type of a variable after a closer look. It only changes to a less
/// certain one, so that variables that depend on each other come to an end.
fn raised(known: Option<Type>, found: Option<Type>) -> Option<Type> {
    let doubts = |kind| match kind {
        None => 0,
        Some(Type::Object) => 2,
        Some(Type::Unknown) => 3,
        Some(_) => 1,
    };
    if known != found && doubts(known) == doubts(found) {
        Some(Type::Unknown)
    } else if doubts(known) < doubts(found) {
        found
    } else {
        known
    }
}

/// The type of a value that comes from one of two places.
fn either(one: Option<Type>, other: Option<Type>) -> Option<Type> {
    Some(match (one?, other?) {
        (one, other) if one == other => one,
        (Type::Unknown, Type::Number | Type::Boolean | Type::Undefined)
        | (Type::Number | Type::Boolean | Type::Undefined, Type::Unknown) => Type::Unknown,
        _ => Type::Object,
    })
}

/// The type of a sum. A text can come out of an object.
fn sum(one: Option<Type>, other: Option<Type>) -> Option<Type> {
    Some(match (one?, other?) {
        (Type::Object | Type::Text, _) | (_, Type::Object | Type::Text) => Type::Object,
        (Type::Unknown, _) | (_, Type::Unknown) => Type::Unknown,
        _ => Type::Number,
    })
}

/// Whether two conditions hold, if that is known.
fn both(one: Option<bool>, other: Option<bool>) -> Option<bool> {
    match (one, other) {
        (Some(false), _) | (_, Some(false)) => Some(false),
        (Some(true), Some(true)) => Some(true),
        _ => None,
    }
}

/// The names that a function defines for itself, without inner functions.
fn own_variables<'t>(node: Node<'t>, found: &mut dyn FnMut(&'t str)) {
    let Node::Statement(statement) = node else {
        return;
    };
    match &statement.kind {
        Action::Variables(list) | Action::For(Start::Variables(list), ..) => {
            list.iter().for_each(|variable| found(&variable.name));
        }
        Action::ForIn(head) => {
            if let Start::Variables(list) = &head.target {
                list.iter().for_each(|variable| found(&variable.name));
            }
        }
        Action::Try(_, clauses, _) => clauses.iter().for_each(|clause| found(&clause.name)),
        Action::Function(function) => {
            function.name.iter().for_each(|name| found(name));
            return;
        }
        _ => {}
    }
    children(node, &mut |child| own_variables(child, found));
}

fn is_arithmetic(operator: &str) -> bool {
    matches!(operator, "+" | "-" | "*" | "/" | "%") || is_bitwise(operator)
}
pub(super) fn is_bitwise(operator: &str) -> bool {
    matches!(operator, "&" | "|" | "^" | "<<" | ">>" | ">>>")
}

/// Whether an expression has the value of a constant.
fn is_constant(value: &Expression) -> bool {
    match &value.kind {
        Kind::Assign("=", _, value) => is_constant(value),
        Kind::Conditional(parts) => taken(parts).is_some_and(is_constant),
        _ => is_literal(value),
    }
}
