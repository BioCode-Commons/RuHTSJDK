// Clean-room unit 06: decimal text of float and double.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/decimal.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 06.

/// The eight modes of `java.math.RoundingMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RoundingMode {
    Up,
    Down,
    Ceiling,
    Floor,
    HalfUp,
    HalfDown,
    HalfEven,
    Unnecessary,
}

/// `java.lang.ArithmeticException` with its message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArithmeticError(pub &'static str);

impl std::fmt::Display for ArithmeticError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for ArithmeticError {}

use std::cmp::Ordering;

impl RoundingMode {
    /// Whether the magnitude grows by one unit when a nonzero part is discarded (Javadoc of `RoundingMode`).
    /// `half`: the discarded part against one half. `None` for `Unnecessary`.
    #[inline]
    pub(crate) fn rounds_up(self, half: Ordering, odd: bool, negative: bool) -> Option<bool> {
        Some(match self {
            RoundingMode::Up => true,
            RoundingMode::Down => false,
            RoundingMode::Ceiling => !negative,
            RoundingMode::Floor => negative,
            RoundingMode::HalfUp => half != Ordering::Less,
            RoundingMode::HalfDown => half == Ordering::Greater,
            RoundingMode::HalfEven => half == Ordering::Greater || (half == Ordering::Equal && odd),
            RoundingMode::Unnecessary => return None,
        })
    }
}
