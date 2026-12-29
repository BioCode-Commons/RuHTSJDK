//! The search for jumps that the engine mixes up.
//!
//! In `try { try { if (x) continue; break; } finally { } } finally { }`, both
//! jumps pass both blocks `finally`. The engine numbers the ways out of the
//! outer block before it knows how many the inner block adds, so both jumps
//! get the same number, and one of them goes where the other one should.

use super::syntax::{children, Action, Kind, Node, Statement};

/// Something around a statement that a jump can end or pass.
enum Level<'t> {
    Function,
    Loop,
    Switch,
    Label(&'t str),
    Try(Attempt),
}

/// A statement `try` with a block `finally`.
struct Attempt {
    start: usize,
    /// Whether a jump from the current place has to run the block `finally`.
    pending: bool,
    /// Where the jumps go that have to run an outer block `finally` as well:
    /// the number of the level, and whether it continues.
    targets: Vec<(usize, bool)>,
    /// Whether one of these jumps has to run this block `finally`.
    delayed: bool,
}

#[derive(Default)]
pub(super) struct Jumps<'t> {
    around: Vec<Level<'t>>,
    found: Option<usize>,
}

impl<'t> Jumps<'t> {
    /// The position of a statement `try` that the engine can leave in a wrong
    /// direction. A loop counts twice if some jumps name its label and others
    /// don't.
    pub(super) fn mixed(mut self, script: &'t [Statement]) -> Option<usize> {
        self.around.push(Level::Function);
        for statement in script {
            self.node(Node::Statement(statement));
        }
        self.found
    }

    fn node(&mut self, node: Node<'t>) {
        let level = match node {
            Node::Statement(statement) => match &statement.kind {
                Action::Try(block, clauses, Some(last)) => {
                    self.around.push(Level::Try(Attempt {
                        start: statement.range.start,
                        pending: true,
                        targets: Vec::new(),
                        delayed: false,
                    }));
                    self.node(Node::Statement(block));
                    for clause in clauses {
                        let guard = clause.guard.iter().map(Node::Expression);
                        guard.for_each(|guard| self.node(guard));
                        self.node(Node::Statement(&clause.block));
                    }
                    if let Some(Level::Try(attempt)) = self.around.last_mut() {
                        attempt.pending = false;
                    }
                    self.node(Node::Statement(last));
                    self.around.pop();
                    return;
                }
                Action::Break(label) => {
                    self.jump(false, |level| match (level, label) {
                        (Level::Label(name), Some(label)) => name == label,
                        (Level::Loop | Level::Switch, None) => true,
                        _ => false,
                    });
                    None
                }
                Action::Continue(label) => {
                    self.jump(true, |level| match (level, label) {
                        (Level::Label(name), Some(label)) => name == label,
                        (Level::Loop, None) => true,
                        _ => false,
                    });
                    None
                }
                Action::Return(_) => {
                    self.jump(false, |level| matches!(level, Level::Function));
                    None
                }
                Action::For(..) | Action::ForIn(_) | Action::While(..) | Action::DoWhile(..) => {
                    Some(Level::Loop)
                }
                Action::Switch(..) => Some(Level::Switch),
                Action::Labelled(name, _) => Some(Level::Label(name)),
                Action::Function(_) => Some(Level::Function),
                _ => None,
            },
            Node::Expression(value) => {
                matches!(value.kind, Kind::Function(_)).then_some(Level::Function)
            }
        };
        let depth = self.around.len();
        self.around.extend(level);
        children(node, &mut |child| self.node(child));
        self.around.truncate(depth);
    }

    /// Note a jump to the innermost level that `ends` accepts.
    fn jump(&mut self, again: bool, ends: impl Fn(&Level<'t>) -> bool) {
        // The engine reports a jump without a target.
        let Some(target) = self.around.iter().rposition(ends) else {
            return;
        };
        let mut outer = false;
        for level in &mut self.around[target..] {
            let Level::Try(attempt) = level else {
                continue;
            };
            if outer {
                if !attempt.targets.contains(&(target, again)) {
                    attempt.targets.push((target, again));
                }
                attempt.delayed |= attempt.pending;
                if attempt.delayed && attempt.targets.len() > 1 {
                    self.found = self.found.or(Some(attempt.start));
                }
            }
            outer |= attempt.pending;
        }
    }
}
