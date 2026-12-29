//! What a script does with names, as far as the check and the rewriting have
//! to know. A name counts wherever it occurs.

use super::{
    host::property_name,
    source::{Uses, JAVA, UNAVAILABLE_GLOBALS},
    syntax::{
        children, function_of, Action, Constant, Expression, Function, Kind, Node, Start, Statement,
    },
};
use std::collections::{HashMap, HashSet};

/// Methods whose arrays and lists belong to the record, so that an assignment
/// to an element would change it in HTSJDK. The binding rejects that.
const RECORD_DATA: &[&str] = &[
    "getAD",
    "getAlleles",
    "getAttribute",
    "getBases",
    "getDisplayBases",
    "getPL",
];

/// What the script does with names, wherever it does it.
#[derive(Default)]
pub(super) struct Names<'t> {
    /// Variables and functions of the script itself.
    pub(super) globals: HashSet<&'t str>,
    /// Names that are the target of an assignment.
    pub(super) assigned: HashSet<&'t str>,
    /// How often a name is read, and how often it is called.
    pub(super) read: HashMap<&'t str, usize>,
    pub(super) called: HashMap<&'t str, usize>,
    /// Names of variables, parameters and functions, with their number.
    pub(super) declared: HashMap<&'t str, usize>,
    /// Properties that the script defines on an object of its own.
    pub(super) properties: HashSet<&'t str>,
    /// The use of a property can run a function of the script.
    accessors: bool,
    /// Variables that hold data of the record, with the method.
    pub(super) record_data: HashMap<&'t str, &'t str>,
    /// The script can reach a function other than by its name.
    pub(super) indirect: bool,
    pub(super) evaluates: bool,
    /// How often the script mentions one of `ARRAY_FUNCTIONS` without a call.
    array_functions: isize,
    /// How often it mentions `match` or `search`, apart from a call with a
    /// regular expression of the script.
    searches: isize,
    /// How many regular expressions with the flag `g` can be used again.
    kept_expressions: isize,
    /// How often the script mentions `lastIndex` or `replace`, apart from a call
    /// with a text or with an expression that is written there.
    last_indexes: isize,
    pub(super) uses: Uses,
}

impl<'t> Names<'t> {
    pub(super) fn collect(script: &'t [Statement]) -> Self {
        let mut names = Self::default();
        names.globals.extend(declarations(script));
        for statement in script {
            names.visit(Node::Statement(statement));
        }
        names.uses.lends_array_functions |= names.array_functions > 0;
        names.uses.expressions |= names.searches > 0;
        names.uses.expressions |= names.kept_expressions > 0 && names.last_indexes > 0;
        names
    }

    fn declare(&mut self, name: &'t str) {
        *self.declared.entry(name).or_default() += 1;
    }

    fn visit(&mut self, node: Node<'t>) {
        if let Some(function) = function_of(node) {
            function.name.iter().for_each(|name| self.declare(name));
            function
                .parameters
                .iter()
                .for_each(|name| self.declare(name));
        }
        match node {
            Node::Expression(expression) => self.expression(expression),
            Node::Statement(statement) => match &statement.kind {
                Action::Variables(list) => {
                    for variable in list {
                        self.declare(&variable.name);
                        if let Some(value) = &variable.value {
                            self.holds(&variable.name, value);
                        }
                    }
                }
                Action::For(Start::Variables(list), ..) => {
                    list.iter()
                        .for_each(|variable| self.declare(&variable.name));
                }
                Action::ForIn(head) => match &head.target {
                    Start::Variables(list) => {
                        list.iter()
                            .for_each(|variable| self.declare(&variable.name));
                    }
                    Start::Expression(target) => self.target(target),
                    Start::None => {}
                },
                Action::Try(_, clauses, _) => {
                    clauses.iter().for_each(|clause| self.declare(&clause.name));
                }
                Action::With(..) => self.indirect = true,
                _ => {}
            },
        }
        children(node, &mut |child| self.visit(child));
    }

    fn expression(&mut self, expression: &'t Expression) {
        match &expression.kind {
            Kind::This => self.indirect = true,
            Kind::Constant(Constant::Text(text)) if text == "use strict" => self.indirect = true,
            Kind::Name(name) => {
                *self.read.entry(name).or_default() += 1;
                match name.as_str() {
                    "eval" => {
                        self.indirect = true;
                        self.evaluates = true;
                        self.uses.element_changes = true;
                        self.uses.property_changes = true;
                        self.uses.last_match = true;
                        self.uses.expressions = true;
                        self.uses.lends_array_functions = true;
                    }
                    "Function" => self.indirect = true,
                    "RegExp" => self.uses.expressions = true,
                    _ => {}
                }
            }
            Kind::Regex { plain, global } => {
                self.uses.expressions |= !plain;
                self.kept_expressions += isize::from(*global);
            }
            Kind::Call(callee, arguments, _) => match &callee.kind {
                Kind::Name(name) => *self.called.entry(name).or_default() += 1,
                Kind::Member(_, name, _) if ARRAY_FUNCTIONS.contains(&name.as_str()) => {
                    self.array_functions -= 1;
                }
                Kind::Member(object, name, _) => {
                    let given = arguments.first().map(|first| &first.kind);
                    let written = matches!(given, Some(Kind::Regex { .. }));
                    let used_up = match name.as_str() {
                        "match" | "replace" | "search" | "split" => given,
                        "exec" | "test" => Some(&object.kind),
                        _ => None,
                    };
                    if let Some(Kind::Regex { global, .. }) = used_up {
                        self.kept_expressions -= isize::from(*global);
                    }
                    if SEARCHES.contains(&name.as_str()) {
                        self.searches -= isize::from(written);
                    }
                    let text = matches!(given, Some(Kind::Constant(Constant::Text(_))));
                    if name == "replace" {
                        self.last_indexes -= isize::from(written || text);
                    }
                }
                Kind::Index(..) => self.uses.expressions = true,
                _ => {}
            },
            Kind::Index(object, index) => {
                if ARRAY_FUNCTIONS
                    .iter()
                    .any(|name| is_constant_text(index, name))
                {
                    self.array_functions += 1;
                }
                self.uses.last_match |=
                    matches!(&object.kind, Kind::Name(name) if name == "RegExp");
                self.last_indexes += isize::from(is_constant_text(index, "lastIndex"));
            }
            Kind::Object(properties) => {
                self.properties
                    .extend(properties.iter().map(|property| property.name.as_str()));
                self.accessors |= properties.iter().any(|property| property.accessor);
            }
            Kind::Member(_, name, _) => match name.as_str() {
                "callee" => self.indirect = true,
                "defineProperty" | "defineProperties" => self.accessors = true,
                "compile" | "constructor" => self.uses.expressions = true,
                "lastIndex" | "replace" => self.last_indexes += 1,
                name if SEARCHES.contains(&name) => self.searches += 1,
                name if ARRAY_FUNCTIONS.contains(&name) => self.array_functions += 1,
                name if name.starts_with('$') || LAST_MATCH.contains(&name) => {
                    self.uses.last_match = true;
                }
                _ => {}
            },
            Kind::Assign(operator, target, value) => {
                self.target(target);
                if let (Kind::Name(name), "=") = (&target.kind, *operator) {
                    self.holds(name, value);
                }
            }
            Kind::Update(target) => self.target(target),
            _ => {}
        }
    }

    fn target(&mut self, target: &'t Expression) {
        match &target.kind {
            Kind::Name(name) => {
                self.assigned.insert(name);
            }
            Kind::Member(_, name, _) => {
                self.properties.insert(name);
                self.uses.property_changes = true;
                self.uses.element_changes |= name == "length";
            }
            Kind::Index(..) => {
                self.uses.property_changes = true;
                self.uses.element_changes = true;
            }
            _ => {}
        }
    }

    fn holds(&mut self, name: &'t str, value: &'t Expression) {
        if let Some(method) = record_data(value) {
            self.record_data.insert(name, method);
        }
    }
}

/// Methods of a text that make a regular expression of another text.
const SEARCHES: &[&str] = &["match", "search"];

/// Properties of RegExp that describe the last match.
pub(super) const LAST_MATCH: &[&str] = &[
    "input",
    "lastMatch",
    "lastParen",
    "leftContext",
    "multiline",
    "rightContext",
];

/// Functions of Array.prototype that Nashorn doesn't run for a Java object, or
/// with another result than for an array.
pub(super) const ARRAY_FUNCTIONS: &[&str] = &[
    "indexOf",
    "join",
    "lastIndexOf",
    "map",
    "pop",
    "push",
    "reverse",
    "shift",
    "slice",
    "sort",
    "splice",
    "toLocaleString",
    "toString",
    "unshift",
];

/// Functions that only calculate something, as those of the records that begin
/// with `get`, `has` or `is`.
const PURE: &[&str] = &[
    "Boolean",
    "Number",
    "String",
    "abs",
    "ceil",
    "charAt",
    "contains",
    "doubleValue",
    "endsWith",
    "equals",
    "equalsIgnoreCase",
    "floor",
    "indexOf",
    "intValue",
    "join",
    "lastIndexOf",
    "length",
    "log",
    "matches",
    "max",
    "min",
    "parseFloat",
    "parseInt",
    "pow",
    "replace",
    "replaceAll",
    "round",
    "size",
    "slice",
    "split",
    "sqrt",
    "startsWith",
    "substr",
    "substring",
    "toFixed",
    "toLowerCase",
    "toString",
    "toUpperCase",
    "trim",
];

/// The method that an expression calls, if it returns data of the record.
pub(super) fn record_data(value: &Expression) -> Option<&str> {
    let method = match &value.kind {
        Kind::Call(callee, ..) => callee,
        _ => value,
    };
    match &method.kind {
        Kind::Member(_, name, _) => RECORD_DATA
            .iter()
            .copied()
            .find(|method| method == name || property_name(method, "get").as_ref() == Some(name)),
        _ => None,
    }
}

/// The variables and functions that a list of statements declares for its
/// function or for the script.
pub(super) fn declarations(list: &[Statement]) -> Vec<&str> {
    fn visit<'t>(node: Node<'t>, names: &mut Vec<&'t str>) {
        let Node::Statement(statement) = node else {
            return;
        };
        match &statement.kind {
            Action::Variables(list) | Action::For(Start::Variables(list), ..) => {
                names.extend(list.iter().map(|variable| variable.name.as_str()));
            }
            Action::ForIn(head) => {
                if let Start::Variables(list) = &head.target {
                    names.extend(list.iter().map(|variable| variable.name.as_str()));
                }
            }
            Action::Function(function) => {
                names.extend(function.name.as_deref());
                return;
            }
            _ => {}
        }
        children(node, &mut |child| visit(child, names));
    }
    let mut names = Vec::new();
    for statement in list {
        visit(Node::Statement(statement), &mut names);
    }
    names
}

pub(super) fn is_true(value: &Constant) -> bool {
    match value {
        Constant::Null => false,
        Constant::Boolean(value) => *value,
        Constant::Number(value) | Constant::Fraction(value) => *value != 0.0 && !value.is_nan(),
        Constant::Text(text) => !text.is_empty(),
    }
}

impl Names<'_> {
    /// Whether all that the script does with a function is to call it by this
    /// name.
    pub(super) fn is_only_called(&self, name: &str) -> bool {
        !self.indirect
            && self.declared.get(name) == Some(&1)
            && self.read.get(name) == self.called.get(name)
            && !self.assigned.contains(name)
    }

    /// Whether nobody can notice that the script evaluates an expression.
    pub(super) fn is_quiet(&self, value: &Expression) -> bool {
        let quiet = |value| self.is_quiet(value);
        let pure = |name: &str| {
            let getter = |start| name.starts_with(start);
            (PURE.contains(&name) || ["get", "has", "is"].into_iter().any(getter))
                && !self.properties.contains(name)
                && !self.declared.contains_key(name)
                && !self.assigned.contains(name)
        };
        match &value.kind {
            Kind::Constant(_) | Kind::This | Kind::Name(_) => true,
            Kind::Member(..) | Kind::Index(..) if self.accessors => false,
            Kind::Member(object, ..) => quiet(object),
            Kind::Unary(operator, operand) => *operator != "delete" && quiet(operand),
            Kind::Binary(_, left, right) | Kind::Index(left, right) => quiet(left) && quiet(right),
            Kind::Call(callee, arguments, _) => {
                let callee = match &callee.kind {
                    Kind::Name(name) => pure(name),
                    Kind::Member(object, name, _) => pure(name) && quiet(object),
                    _ => false,
                };
                callee && arguments.iter().all(quiet)
            }
            _ => false,
        }
    }

    /// Whether `&&` or `||` in an expression can skip something that has an
    /// effect, or that can fail.
    pub(super) fn can_skip_effects(&self, value: &Expression) -> bool {
        if let Kind::Binary("&&" | "||", _, right) = &value.kind {
            if !self.is_quiet(right) || self.has_unknown_name(right) {
                return true;
            }
        }
        let mut found = false;
        children(Node::Expression(value), &mut |child| {
            if let Node::Expression(child) = child {
                found = found || self.can_skip_effects(child);
            }
        });
        found
    }

    fn has_unknown_name(&self, value: &Expression) -> bool {
        if let Kind::Name(name) = &value.kind {
            return !self.declared.contains_key(name.as_str());
        }
        let mut found = false;
        children(Node::Expression(value), &mut |child| {
            if let Node::Expression(child) = child {
                found = found || self.has_unknown_name(child);
            }
        });
        found
    }

    /// `typeof` for a global name that this binding lacks.
    pub(super) fn global_type(
        &self,
        operand: &Expression,
        own: &dyn Fn(&str) -> bool,
    ) -> Option<&'static str> {
        match &operand.kind {
            Kind::Name(name) if !own(name) => UNAVAILABLE_GLOBALS
                .iter()
                .find(|(global, _)| global == name)
                .map(|(_, kind)| *kind),
            Kind::Member(object, name, _) => {
                let java = matches!(&object.kind, Kind::Name(global) if global == "Java");
                (java && !own("Java") && JAVA.contains(&name.as_str())).then_some("function")
            }
            _ => None,
        }
    }

    /// The value of a condition that doesn't depend on the record.
    pub(super) fn constant(
        &self,
        value: &Expression,
        own: &dyn Fn(&str) -> bool,
    ) -> Option<Constant> {
        let constant = |value| self.constant(value, own);
        match &value.kind {
            Kind::Constant(value) => Some(value.clone()),
            Kind::Unary("!", operand) => {
                constant(operand).map(|value| Constant::Boolean(!is_true(&value)))
            }
            Kind::Unary("typeof", operand) => self
                .global_type(operand, own)
                .map(|kind| Constant::Text(kind.to_owned())),
            Kind::Binary(operator @ ("&&" | "||"), left, right) => {
                let left = constant(left)?;
                if is_true(&left) == (*operator == "&&") {
                    constant(right)
                } else {
                    Some(left)
                }
            }
            Kind::Binary(operator, left, right) => {
                let (left, right) = (constant(left)?, constant(right)?);
                if std::mem::discriminant(&left) != std::mem::discriminant(&right) {
                    return None;
                }
                match *operator {
                    "==" | "===" => Some(Constant::Boolean(left == right)),
                    "!=" | "!==" => Some(Constant::Boolean(left != right)),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

pub(super) fn is_constant_text(value: &Expression, text: &str) -> bool {
    matches!(&value.kind, Kind::Constant(Constant::Text(value)) if value == text)
}

/// Where the functions of the script start, if no part of it can tell whether
/// they run once or for every record. That holds as long as the script only
/// calls these functions by their names.
pub(super) fn constant_functions(script: &[Statement], names: &Names<'_>) -> HashSet<usize> {
    let functions: Vec<_> = script
        .iter()
        .filter_map(|statement| match &statement.kind {
            Action::Function(function) => Some(&**function),
            _ => None,
        })
        .collect();
    let only_called =
        |function: &&Function| names.is_only_called(function.name.as_deref().unwrap_or_default());
    if !functions.iter().all(only_called) {
        return HashSet::new();
    }
    functions
        .iter()
        .map(|function| function.range.start)
        .collect()
}
