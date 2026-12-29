//! The search for something that no script can get from this binding, before
//! the first record.

use super::{
    constants::{is_literal, truth},
    flow::flow,
    host::property_name,
    names::{declarations, is_true, record_data, Names},
    source::{unavailable, Missing, UNAVAILABLE_GLOBALS},
    syntax::{
        children, function_of, Action, Body, Expression, Function, Kind, Node, Start, Statement,
    },
};
use std::collections::HashSet;

/// Methods of texts that this binding lacks. Nashorn compares with the rules
/// of the user's language.
const TEXT_MISSING: &[&str] = &["localeCompare"];

/// Names that make Nashorn call a function of the script by itself.
const HOOKS: &[&str] = &["__noSuchProperty__", "__noSuchMethod__", "__noSuchCall__"];

/// Every function has a variable of this name.
const ARGUMENTS: &str = "arguments";

/// The search for something that no script can get from this binding.
pub(super) struct Check<'t> {
    names: &'t Names<'t>,
    missing: &'t [Missing],
    /// The names that each function around the current place defines.
    scopes: Vec<HashSet<&'t str>>,
    /// The number of `with` statements around the current place.
    objects: usize,
    found: Option<(usize, String)>,
}

impl<'t> Check<'t> {
    pub(super) fn new(names: &'t Names<'t>, missing: &'t [Missing]) -> Self {
        Self {
            names,
            missing,
            scopes: Vec::new(),
            objects: 0,
            found: None,
        }
    }

    pub(super) fn run(mut self, script: &'t [Statement]) -> Option<(usize, String)> {
        self.list(script);
        self.found
    }

    fn report(&mut self, position: usize, reason: impl FnOnce() -> String) {
        if self.found.is_none() {
            self.found = Some((position, reason()));
        }
    }

    /// Whether a name belongs to the script at the current place.
    fn own(&self, name: &str) -> bool {
        (self.objects > 0 && self.names.properties.contains(name))
            || self.names.globals.contains(name)
            || self.names.assigned.contains(name)
            || self.scopes.iter().any(|scope| scope.contains(name))
    }

    /// Statements in a row. Nothing runs after a jump, but declarations take
    /// effect wherever they are.
    fn list(&mut self, list: &'t [Statement]) {
        let mut runs = true;
        for (index, statement) in list.iter().enumerate() {
            if runs || matches!(statement.kind, Action::Function(_)) {
                self.node(Node::Statement(statement));
            }
            let has_effect =
                |next: &Statement| !matches!(next.kind, Action::Function(_) | Action::Empty);
            if runs && flow(statement).hides_end() && list[index + 1..].iter().any(has_effect) {
                self.report(statement.range.start, || {
                    "Nashorn never runs the statements after this one. Each case of a switch ends, for example with return, and Nashorn overlooks that a break inside of a case leads there. That is not available to script filters in this implementation.".into()
                });
            }
            runs &= !matches!(
                statement.kind,
                Action::Break(_) | Action::Continue(_) | Action::Return(_) | Action::Throw(_)
            );
        }
    }

    fn function(&mut self, function: &'t Function) {
        let mut scope: HashSet<&str> = function.parameters.iter().map(String::as_str).collect();
        scope.extend(function.name.as_deref());
        scope.insert(ARGUMENTS);
        if let Body::Block(list) = &function.body {
            scope.extend(declarations(list));
        }
        self.scopes.push(scope);
        match &function.body {
            Body::Block(list) => self.list(list),
            Body::Value(value) => self.node(Node::Expression(value)),
        }
        self.scopes.pop();
    }

    fn children(&mut self, node: Node<'t>) {
        children(node, &mut |child| self.node(child));
    }

    /// Whether an expression or statement gives a new value to a variable of the
    /// function around it.
    fn changes(&self, node: Node) -> bool {
        // A clause `catch` has a scope of its own, inside of that function.
        let function = self
            .scopes
            .iter()
            .rposition(|scope| scope.contains(ARGUMENTS));
        let own = |name: &str| {
            function.is_some_and(|at| self.scopes[at..].iter().any(|scope| scope.contains(name)))
        };
        let found = match node {
            Node::Expression(value) => match &value.kind {
                Kind::Assign(_, target, _) | Kind::Update(target) => {
                    matches!(&target.kind, Kind::Name(name) if own(name))
                }
                _ => false,
            },
            Node::Statement(statement) => match &statement.kind {
                Action::Variables(list) | Action::For(Start::Variables(list), ..) => {
                    list.iter().any(|variable| variable.value.is_some())
                }
                Action::ForIn(_) => true,
                _ => false,
            },
        };
        let mut found = found && function.is_some();
        if function_of(node).is_none() {
            children(node, &mut |child| found = found || self.changes(child));
        }
        found
    }

    /// Look for a `break` in a block `finally` that skips a new value for a
    /// variable of the function. Nashorn can mix up the types of the variable
    /// there and gives it a wrong value, or none at all.
    fn skipped_changes(&mut self, node: Node<'t>) {
        if function_of(node).is_some() {
            return;
        }
        if let Node::Statement(statement) = node {
            let left_by_break = match &statement.kind {
                Action::Switch(..) | Action::Labelled(..) => true,
                Action::While(test, _) | Action::DoWhile(_, test) => truth(test) == Some(true),
                Action::For(_, test, ..) => {
                    test.as_ref().is_none_or(|test| truth(test) == Some(true))
                }
                _ => false,
            };
            if left_by_break && flow(statement).jumps && self.changes(node) {
                self.report(statement.range.start, || {
                    unavailable("A break in a finally block that skips the change of a variable")
                });
            }
        }
        children(node, &mut |child| self.skipped_changes(child));
    }

    /// For Nashorn, `(a, 1)` is a constant as a condition. It forgets `a` in the
    /// head of a loop, and mixes up the types of the values behind `?`.
    fn condition(&mut self, test: &'t Expression) {
        let mut last = test;
        while let Kind::Comma(items) = &last.kind {
            let Some(item) = items.last() else { return };
            last = item;
        }
        if !std::ptr::eq(last, test) && is_literal(last) {
            self.report(test.range.start, || {
                unavailable("A condition that ends with a constant behind a comma")
            });
        }
    }

    /// Check one of two branches, or both if the condition can vary.
    fn branches(&mut self, test: &'t Expression, yes: Option<Node<'t>>, no: Option<Node<'t>>) {
        self.node(Node::Expression(test));
        let known = self.names.constant(test, &|name| self.own(name));
        let known = known.map(|value| is_true(&value));
        for (branch, wanted) in [(yes, true), (no, false)] {
            if let Some(branch) = branch.filter(|_| known.is_none_or(|known| known == wanted)) {
                self.node(branch);
            }
        }
    }

    fn node(&mut self, node: Node<'t>) {
        match node {
            Node::Statement(statement) => self.statement(node, statement),
            Node::Expression(expression) => self.expression(node, expression),
        }
    }

    fn statement(&mut self, node: Node<'t>, statement: &'t Statement) {
        match &statement.kind {
            Action::Block(list) => self.list(list),
            Action::Function(function) => {
                let name = function.name.as_deref().unwrap_or_default();
                self.hook(name, statement.range.start);
                // A function that nothing mentions never runs.
                if self.names.read.contains_key(name) || self.names.indirect {
                    self.function(function);
                }
            }
            Action::If(test, yes, no) => self.branches(
                test,
                Some(Node::Statement(yes)),
                no.as_deref().map(Node::Statement),
            ),
            Action::While(test, inner) => {
                self.condition(test);
                self.branches(test, Some(Node::Statement(inner)), None);
            }
            Action::DoWhile(_, test) | Action::For(_, Some(test), ..) => {
                self.condition(test);
                self.children(node);
            }
            Action::Switch(value, cases) => {
                self.node(Node::Expression(value));
                let mut default = false;
                for (test, list) in cases {
                    default |= test.is_none();
                    // Nashorn gives the variable its old value again when it
                    // goes back to `default`.
                    if let Some(test) = test
                        .as_ref()
                        .filter(|test| default && self.changes(Node::Expression(test)))
                    {
                        self.report(test.range.start, || {
                            unavailable("A new value for a variable in a case behind default")
                        });
                    }
                    test.iter()
                        .for_each(|test| self.node(Node::Expression(test)));
                    self.list(list);
                }
            }
            Action::With(object, inner) => {
                self.node(Node::Expression(object));
                self.objects += 1;
                self.node(Node::Statement(inner));
                self.objects -= 1;
            }
            Action::Try(block, clauses, last) => {
                self.node(Node::Statement(block));
                for clause in clauses {
                    self.scopes.push([clause.name.as_str()].into());
                    clause
                        .guard
                        .iter()
                        .for_each(|guard| self.node(Node::Expression(guard)));
                    self.node(Node::Statement(&clause.block));
                    self.scopes.pop();
                }
                if let Some(last) = last {
                    self.skipped_changes(Node::Statement(last));
                    self.node(Node::Statement(last));
                }
            }
            Action::ForIn(head) => {
                if let Start::Expression(target) = &head.target {
                    self.target(target);
                }
                self.node(Node::Expression(&head.object));
                self.node(Node::Statement(&head.body));
            }
            _ => self.children(node),
        }
    }

    fn expression(&mut self, node: Node<'t>, expression: &'t Expression) {
        let start = expression.range.start;
        match &expression.kind {
            Kind::Function(function) => self.function(function),
            Kind::Name(name) => self.global(name, start),
            Kind::Member(object, name, at) => {
                match &object.kind {
                    Kind::Name(global) if global == "Java" && !self.own("Java") => {
                        if name != "from" {
                            self.report(start, || unavailable(&format!("Java.{name}")));
                        }
                        return;
                    }
                    Kind::This if !self.names.properties.contains(name.as_str()) => {
                        self.global(name, at.start);
                        if name == "eval" {
                            self.report(start, || unavailable("eval as a value"));
                        }
                    }
                    _ => {}
                }
                self.children(node);
            }
            Kind::Unary("typeof", operand) => {
                // The result is known, so this doesn't need the object.
                if self
                    .names
                    .global_type(operand, &|name| self.own(name))
                    .is_none()
                {
                    self.children(node);
                }
            }
            Kind::Binary("&&", left, right) => {
                self.branches(left, Some(Node::Expression(right)), None);
            }
            Kind::Binary("||", left, right) => {
                self.branches(left, None, Some(Node::Expression(right)));
            }
            Kind::Conditional(parts) => {
                let [test, yes, no] = &**parts;
                self.condition(test);
                self.branches(
                    test,
                    Some(Node::Expression(yes)),
                    Some(Node::Expression(no)),
                );
            }
            Kind::Call(callee, arguments, _) => {
                self.call(callee);
                arguments
                    .iter()
                    .for_each(|item| self.node(Node::Expression(item)));
            }
            Kind::New(class, _) => {
                self.constructor(class);
                self.children(node);
            }
            Kind::Object(properties) => {
                for property in properties {
                    self.hook(&property.name, property.value.range.start);
                }
                self.children(node);
            }
            Kind::Assign(operator, target, value) => {
                if *operator != "=" {
                    self.node(Node::Expression(target));
                }
                self.target(target);
                self.node(Node::Expression(value));
            }
            Kind::Update(target) => {
                self.node(Node::Expression(target));
                self.target(target);
            }
            _ => self.children(node),
        }
    }

    /// The target of an assignment. Its parts are still read.
    fn target(&mut self, target: &'t Expression) {
        match &target.kind {
            Kind::Name(name) => self.hook(name, target.range.start),
            Kind::Member(object, name, at) => {
                self.hook(name, at.start);
                self.node(Node::Expression(object));
            }
            Kind::Index(object, index) => {
                let method = match &object.kind {
                    Kind::Name(name) => self.names.record_data.get(name.as_str()).copied(),
                    _ => record_data(object),
                };
                let own = |method: &str| {
                    let property = property_name(method, "get");
                    property.is_some_and(|name| self.names.properties.contains(name.as_str()))
                };
                if let Some(method) = method.filter(|method| !own(method)) {
                    self.report(target.range.start, || {
                        format!(
                            "The script changes an element of {method}. That is not available to script filters in this implementation."
                        )
                    });
                }
                self.node(Node::Expression(object));
                self.node(Node::Expression(index));
            }
            _ => {}
        }
    }

    fn call(&mut self, callee: &'t Expression) {
        match &callee.kind {
            Kind::Name(name) if name == "eval" => {}
            Kind::Member(object, name, at) => {
                let class = self
                    .missing
                    .iter()
                    .chain(&[
                        ("Stream", super::stream::STREAM_MISSING),
                        ("String", TEXT_MISSING),
                    ])
                    .find(|(_, names)| names.contains(&name.as_str()))
                    .map(|(class, _)| class)
                    .filter(|_| !self.names.properties.contains(name.as_str()));
                // The methods of Java are checked with the name.
                let java = matches!(&object.kind, Kind::Name(global) if global == "Java");
                if let Some(class) = class.filter(|_| !java) {
                    self.report(at.start, || unavailable(&format!("{class}.{name}")));
                }
                self.node(Node::Expression(callee));
            }
            _ => {
                self.constructor(callee);
                self.node(Node::Expression(callee));
            }
        }
    }

    /// Function("return x") would need the same preparation as the script.
    fn constructor(&mut self, class: &'t Expression) {
        if matches!(&class.kind, Kind::Name(name) if name == "Function") && !self.own("Function") {
            self.report(class.range.start, || {
                unavailable("The constructor Function")
            });
        }
    }

    fn global(&mut self, name: &'t str, position: usize) {
        if self.own(name) {
            return;
        }
        let known = UNAVAILABLE_GLOBALS
            .iter()
            .any(|(global, _)| *global == name);
        // A script has no arguments, but Nashorn defines the object.
        if known || (name == ARGUMENTS && self.scopes.is_empty()) {
            self.report(position, || unavailable(name));
        } else if name == "eval" {
            self.report(position, || unavailable("eval as a value"));
        }
    }

    fn hook(&mut self, name: &str, position: usize) {
        if HOOKS.contains(&name) {
            self.report(position, || unavailable(name));
        }
    }
}
