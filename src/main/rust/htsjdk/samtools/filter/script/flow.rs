//! Where the statements of a script lead to. Nashorn drops what follows some
//! statements that never end, and doesn't look at the variables in there. Behind
//! the others, it doesn't count what a function reads and assigns.

use super::{
    constants::truth,
    syntax::{children, function_of, Action, Expression, Node, Statement},
};

/// What a statement can lead to. The answers for a statement need those for the
/// statements inside of it, so each statement keeps its own.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Flow {
    /// It contains a `break` or `continue` that can run.
    pub(super) jumps: bool,
    /// It leads to a `break` that leaves the loop or `switch` around it.
    leaves: bool,
    /// It leads to a `continue` of the loop around it, without a label.
    repeats: bool,
    /// Its end can't be reached.
    pub(super) never_ends: bool,
    /// Nashorn drops what follows. It never does so behind a loop with a
    /// `break` or `continue` anywhere inside, nor behind a label with a `break`
    /// for it, even if this can't run. But it overlooks a `break` that leaves
    /// a `switch`.
    drops: bool,
}

impl Flow {
    /// Nashorn drops what follows, but a `break` leads there.
    pub(super) fn hides_end(self) -> bool {
        self.drops && !self.never_ends
    }
}

pub(super) fn flow(statement: &Statement) -> Flow {
    *statement
        .flow
        .get_or_init(|| find(statement, &mut Vec::new()))
}

/// Whether Nashorn drops what follows after a statement in the same list.
pub(super) fn is_last(statement: &Statement) -> bool {
    is_jump(statement) || flow(statement).drops
}
fn is_jump(statement: &Statement) -> bool {
    matches!(statement.kind, Action::Break(_) | Action::Continue(_))
}

/// The statements of a list that something leads to.
fn reached(statements: &[Statement]) -> &[Statement] {
    let last = statements.iter().position(|one| flow(one).never_ends);
    last.map_or(statements, |last| &statements[..=last])
}

fn list(statements: &[Statement]) -> Flow {
    let last = statements.iter().position(is_last);
    let kept = last.map_or(statements, |last| &statements[..=last]);
    let reached = reached(kept);
    Flow {
        jumps: kept.iter().any(|statement| flow(statement).jumps),
        leaves: reached.iter().any(|statement| flow(statement).leaves),
        repeats: reached.iter().any(|statement| flow(statement).repeats),
        never_ends: reached.last().is_some_and(|last| flow(last).never_ends),
        drops: kept.last().is_some_and(|last| flow(last).drops),
    }
}

/// `labels` are those of the statement itself.
fn find<'t>(statement: &'t Statement, labels: &mut Vec<&'t str>) -> Flow {
    let always = |test: &Expression| truth(test) == Some(true);
    match &statement.kind {
        Action::Return(_) | Action::Throw(_) => Flow {
            never_ends: true,
            drops: true,
            ..Flow::default()
        },
        Action::Break(label) => Flow {
            jumps: true,
            leaves: label.is_none(),
            never_ends: true,
            ..Flow::default()
        },
        Action::Continue(label) => Flow {
            jumps: true,
            repeats: label.is_none(),
            never_ends: true,
            ..Flow::default()
        },
        Action::Function(_) => Flow::default(),
        Action::Block(statements) => list(statements),
        Action::If(test, yes, no) => {
            let no = no.as_ref().map(|no| flow(no)).unwrap_or_default();
            match truth(test) {
                Some(true) => flow(yes),
                Some(false) => no,
                None => either(flow(yes), no),
            }
        }
        Action::Try(block, clauses, last) => {
            let ways = clauses.iter().map(|clause| flow(&clause.block));
            let all = ways.fold(flow(block), either);
            let last = last.as_ref().map(|last| flow(last)).unwrap_or_default();
            // A block `finally` without an end cancels the jumps before it.
            let kept = !last.never_ends;
            Flow {
                jumps: all.jumps || last.jumps,
                leaves: kept && all.leaves || last.leaves,
                repeats: kept && all.repeats || last.repeats,
                never_ends: all.never_ends || last.never_ends,
                drops: all.drops || last.drops,
            }
        }
        Action::Switch(_, cases) => {
            let complete = cases.iter().any(|(test, _)| test.is_none());
            let last = cases.last().map(|(_, last)| list(last));
            let all = cases.iter().map(|(_, one)| list(one)).reduce(either);
            let all = all.unwrap_or_default();
            Flow {
                leaves: false,
                never_ends: complete && !all.leaves && last.is_some_and(|last| last.never_ends),
                drops: complete && all.drops,
                ..all
            }
        }
        Action::For(_, test, _, inner) => repeated(test.as_ref().is_none_or(always), flow(inner)),
        Action::While(test, inner) => repeated(always(test), flow(inner)),
        Action::DoWhile(inner, test) => {
            let once = flow(inner);
            let all = repeated(always(test), once);
            Flow {
                never_ends: all.never_ends || !once.leaves && !goes_on(inner, labels),
                drops: all.drops || once.drops && !once.jumps,
                ..all
            }
        }
        Action::Labelled(name, inner) => {
            labels.push(name);
            let all = find(inner, labels);
            Flow {
                never_ends: all.never_ends && !leads_to(inner, &Jump::Break(name)),
                drops: all.drops && !has_break(Node::Statement(inner), name),
                ..all
            }
        }
        Action::With(_, inner) => flow(inner),
        Action::ForIn(_) => {
            let mut jumps = false;
            children(Node::Statement(statement), &mut |child| {
                if let Node::Statement(inner) = child {
                    jumps |= flow(inner).jumps;
                }
            });
            Flow {
                jumps,
                ..Flow::default()
            }
        }
        _ => Flow::default(),
    }
}

/// One of two statements runs.
fn either(one: Flow, other: Flow) -> Flow {
    Flow {
        jumps: one.jumps || other.jumps,
        leaves: one.leaves || other.leaves,
        repeats: one.repeats || other.repeats,
        never_ends: one.never_ends && other.never_ends,
        drops: one.drops && other.drops,
    }
}

/// A loop, whose condition can be a constant.
fn repeated(endless: bool, inner: Flow) -> Flow {
    Flow {
        jumps: inner.jumps,
        never_ends: endless && !inner.leaves,
        drops: endless && !inner.jumps,
        ..Flow::default()
    }
}

/// Whether the body of a loop leads to the condition behind it, or to the update
/// of a `for` loop. `labels` are those of the loop.
pub(super) fn goes_on(inner: &Statement, labels: &[&str]) -> bool {
    let body = flow(inner);
    let next = |label: &&str| leads_to(inner, &Jump::Continue(label));
    !body.never_ends || body.repeats || labels.iter().any(next)
}

/// Whether a `break` with this label stands anywhere inside.
fn has_break(node: Node, label: &str) -> bool {
    if let Node::Statement(statement) = node {
        if matches!(&statement.kind, Action::Break(Some(name)) if name == label) {
            return true;
        }
    }
    let mut found = false;
    if function_of(node).is_none() {
        children(node, &mut |child| found = found || has_break(child, label));
    }
    found
}

enum Jump<'t> {
    Break(&'t str),
    Continue(&'t str),
}

/// Whether a statement leads to a jump with a label.
fn leads_to(statement: &Statement, jump: &Jump) -> bool {
    let any = |list| reached(list).iter().any(|one| leads_to(one, jump));
    match (&statement.kind, jump) {
        (Action::Break(name), Jump::Break(label))
        | (Action::Continue(name), Jump::Continue(label)) => name.as_deref() == Some(*label),
        (Action::Function(_), _) => false,
        (Action::Block(list), _) => any(list),
        (Action::Switch(_, cases), _) => cases.iter().any(|(_, list)| any(list)),
        (Action::If(test, yes, no), _) => {
            let truth = truth(test);
            let no = no.as_ref().filter(|_| truth != Some(true));
            truth != Some(false) && leads_to(yes, jump) || no.is_some_and(|no| leads_to(no, jump))
        }
        (Action::While(test, _) | Action::For(_, Some(test), ..), _)
            if truth(test) == Some(false) =>
        {
            false
        }
        (Action::Try(_, _, Some(last)), _) if flow(last).never_ends => leads_to(last, jump),
        _ => {
            let mut found = false;
            children(Node::Statement(statement), &mut |child| {
                if let Node::Statement(child) = child {
                    found = found || leads_to(child, jump);
                }
            });
            found
        }
    }
}
