// Clean-room unit 12, second writing: java.util.stream sums of doubles.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/double_sum.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 12.

//! The three results of a sequential stream of doubles.
//!
//! One pass over the values keeps two sums side by side: Kahan's compensated sum, which gives the
//! answer in nearly every case (R1, R2), and the ordinary sum from left to right, which is needed
//! only when infinities have turned the compensated one into NaN (R3).

/// The sum of the values and their number.
struct Total {
    sum: f64,
    count: u64,
}

fn total(values: impl IntoIterator<Item = f64>) -> Total {
    let mut compensated = 0.0_f64; // R1: positive zeros at the start
    let mut excess = 0.0_f64; // what rounding has added to `compensated` beyond the exact sum
    let mut ordinary = 0.0_f64;
    let mut count = 0_u64;
    for value in values {
        let wanted = value - excess;
        let next = compensated + wanted;
        excess = (next - compensated) - wanted;
        compensated = next;
        ordinary += value;
        count += 1;
    }
    let corrected = compensated - excess; // R2
    let sum = if corrected.is_nan() && ordinary.is_infinite() {
        ordinary // R3
    } else {
        corrected
    };
    Total { sum, count }
}

impl Total {
    /// R4: one division of the finished sum; the count is exact as a double up to 2^53.
    fn average(&self) -> f64 {
        self.sum / self.count as f64
    }
}

/// `DoubleStream.sum()`, `Collectors.summingDouble` and `DoubleSummaryStatistics.getSum()` for a
/// sequential stream with these elements in encounter order; positive zero for an empty stream.
///
/// ```
/// use java_behavior::double_sum::sum_sequential;
/// assert_eq!(sum_sequential([0.1, 0.2, 0.3]), 0.6); // the ordinary sum is 0.6000000000000001
/// ```
pub fn sum_sequential(values: impl IntoIterator<Item = f64>) -> f64 {
    total(values).sum
}

/// `DoubleStream.average()`; `None` for an empty stream (R5).
pub fn average_sequential(values: impl IntoIterator<Item = f64>) -> Option<f64> {
    let total = total(values);
    (total.count > 0).then(|| total.average())
}

/// `Collectors.averagingDouble` and `DoubleSummaryStatistics.getAverage()`; positive zero for an
/// empty stream (R5).
pub fn averaging_collector(values: impl IntoIterator<Item = f64>) -> f64 {
    average_sequential(values).unwrap_or(0.0)
}
