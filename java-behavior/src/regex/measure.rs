// Clean-room unit r2-regex: java.util.regex.
// Written from public documents, the Unicode Character Database 13.0 and black-box observation of the reference JVM (Temurin 17,
// Linux x86-64), without OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/regex.md. The probes, their raw
// output and the acceptance report are kept outside of this repository, in the evidence archive of the project under this unit.

// LBH, LBX, behind. Measure a finished region. Parentheses by themselves
// do not reset the running length. Alternatives and products start afresh.
use crate::regex::program::*;
pub fn bounds(code: &[Op]) -> Option<(usize, usize)> {
    let (a, b) = measure(code, 0)?;
    Some((a, b as u32 as usize))
}
fn measure(code: &[Op], prefix: i32) -> Option<(usize, i32)> {
    let (mut min, mut max) = (0usize, prefix);
    let mut i = 0;
    let mut before = 0i32;
    while i < code.len() {
        match code[i] {
            Op::One(..) | Op::FallibleClass(..) => {
                min = min.saturating_add(1);
                max = max.wrapping_add(1)
            }
            Op::Line => {
                min = min.saturating_add(1);
                max = max.wrapping_add(2)
            }
            // LBX35 and enum-pairs-in-group. A cluster requires
            // one position but contributes no backward reach.
            Op::Cluster => min = min.saturating_add(1),
            Op::Ref(..) => return None,
            Op::Check(Probe::Atomic, n) => {
                let (a, b) = measure(&code[i + 1..i + n - 1], max)?;
                min = min.saturating_add(a);
                max = b;
                i += n;
                continue;
            }
            Op::Check(_, d) => {
                i += d;
                continue;
            }
            Op::Branch(d) => {
                let Op::Skip(skip) = code[i + d - 1] else {
                    return None;
                };
                let end = i + d - 1 + skip;
                let mut shortest = usize::MAX;
                let mut longest = -1;
                while let Op::Branch(n) = code[i] {
                    if !matches!(code[i+n-1],Op::Skip(j) if i+n-1+j==end) {
                        break;
                    }
                    let (a, b) = measure(&code[i + 1..i + n - 1], 0)?;
                    shortest = shortest.min(a);
                    longest = longest.max(b);
                    i += n;
                    if i == end {
                        break;
                    }
                }
                let (a, b) = measure(&code[i..end], 0)?;
                min = min.saturating_add(shortest.min(a));
                max = max.wrapping_add(longest.max(b));
                before = before.wrapping_add(max);
                max = 0;
                i = end;
                continue;
            }
            Op::Loop(q, n) => {
                if !q.commit && !q.optional() {
                    return None;
                }
                if q.optional() && (q.mode == Mode::Keep || !q.group) {
                    max = measure(&code[i + 1..i + n - 1], max)?.1;
                    i += n;
                    continue;
                }
                let (a, b) = measure(&code[i + 1..i + n - 1], 0)?;
                min = min.saturating_add(a.saturating_mul(q.min));
                let branch = q.optional() && q.group && q.mode != Mode::Keep;
                let total = max.wrapping_add(if branch {
                    b.max(0)
                } else {
                    b.wrapping_mul(q.max as i32)
                });
                // backward-overflow. An explicit upper endpoint at
                // the largest legal value still uses checked products.
                if !q.scalar && (!q.optional() || q.mode == Mode::Keep) && total < max {
                    return None;
                }
                max = total;
                if branch {
                    before = before.wrapping_add(max);
                    max = 0
                }
                i += n;
                continue;
            }
            _ => (),
        }
        i += 1
    }
    Some((min, before.wrapping_add(max)))
}
