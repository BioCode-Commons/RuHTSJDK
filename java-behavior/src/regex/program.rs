// Clean-room unit r2-regex: java.util.regex.
// Written from public documents, the Unicode Character Database 13.0 and black-box observation of the reference JVM (Temurin 17,
// Linux x86-64), without OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/regex.md. The probes, their raw
// output and the acceptance report are kept outside of this repository, in the evidence archive of the project under this unit.

// Relative distances allow a quantifier to wrap an already parsed region.
use crate::regex::property::Property;
pub const I: u8 = 1;
pub const U: u8 = 2;
pub const CLASS: u8 = 4;
pub const M: u8 = 8;
pub const D: u8 = 16;
pub const S: u8 = 32;
pub const X: u8 = 64;
// answers/unicode. Literal runs fold even their uncased members.
pub const RUN: u8 = 128;
pub const CLASS_DEPTH: usize = 220;
// At each level, the previous intersection, the current union and
// a partial nested right operand can coexist. Reserve two scratch slots.
pub const CLASS_SLOTS: usize = 3 * (CLASS_DEPTH + 1) + 2;
pub const MAX: usize = i32::MAX as usize;
#[derive(Debug, Clone, Copy)]
pub enum Member {
    List(usize),
    Literal(u32),
    Range(u32, u32),
    Property(Property),
    Not,
    Missing,
    Or,
    Last,
    And,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    Greedy,
    Lazy,
    Keep,
}
#[derive(Debug, Clone, Copy)]
pub struct Repeat {
    pub min: usize,
    pub max: usize,
    pub mode: Mode,
    pub commit: bool,
    pub capture: usize,
    pub memo: usize,
    pub scalar: bool,
    pub explicit_limit: bool,
    pub group: bool,
}
impl Repeat {
    pub fn optional(self) -> bool {
        self.min == 0 && self.max == 1
    }
}
#[derive(Debug, Clone, Copy)]
pub enum Probe {
    Atomic,
    Ahead(bool),
    Behind(bool, usize, usize, bool),
}
#[derive(Debug, Clone, Copy)]
pub enum Test {
    Literal(u32),
    Dot,
    Class(usize),
    Property(Property, bool),
}
#[derive(Debug, Clone, Copy)]
pub enum Op {
    One(Test, u8),
    FallibleClass(usize, u8),
    Line,
    Cluster,
    Edge(char, u8),
    Ref(usize, u8),
    Branch(usize),
    Skip(usize),
    Open,
    Close(usize, usize),
    Check(Probe, usize),
    Checked,
    Loop(Repeat, usize),
    Again(usize),
}
#[derive(Debug, Clone, Copy)]
pub struct Width {
    pub min: usize,
    pub choice: bool,
    pub stop: bool,
}
impl Width {
    pub const ZERO: Self = Self {
        min: 0,
        choice: false,
        stop: false,
    };
    pub fn atom(op: Op) -> Self {
        match op {
            Op::One(..) | Op::FallibleClass(..) | Op::Line => Self {
                min: 1,
                ..Self::ZERO
            },
            _ => Self::ZERO,
        }
    }
    pub fn append(&mut self, b: Self) {
        if !self.stop {
            self.min = self.min.saturating_add(b.min)
        }
        self.stop |= b.stop;
        self.choice |= b.choice;
    }
    pub fn union(&mut self, b: Self) {
        // cluster-branches. A repeat can stop counting within either
        // arm. Only the shorter count carries into the common suffix.
        self.min = self.min.min(b.min);
        self.choice = true;
        self.stop = false;
    }
}
