<!-- Rules of `src/parallel_sort.rs`, clean-room unit 05, second writing: java.util.Arrays.parallelSort of objects. First part: the rules of the author of this module. Second part: the rules and
experiments of the first author (`given/MODEL.md` in the first part). MODEL.md in the comments of the code is the first part. `evidence/`,
`probe/`, `given/` and REPORT.md belong to the evidence archive of the project, which is not part of this repository. -->

---

# Unit 05: rules for Arrays.parallelSort of objects

"Given" is `given/MODEL.md` (P1 to P8) with its experiments: D = Splits, I = Interruptions, Orders, Compact. "Own" is in
`probe/` and `evidence/` here: Runs (random runs; order, number of comparisons, and a digest of all ordered pairs compared
that does not depend on their sequence) and the parallelism table of `probe/run.sh parallelism`.

| Rule | Text | Support |
|---|---|---|
| R1 | The result depends on the length n of the range, on the answers of the comparator and on the parallelism p that `ForkJoinPool.getCommonPoolParallelism()` returns; not on where the range begins, on timing, or on how p was set. For n <= 8192, or p = 1, the range is sorted by the sequential sort of the same JVM (unit 04). | Given P1 (D: no gaps for equal keys at 8192, gaps at 8193). Own table: with 1 or 2 processors, or the property set to 0, 1 or -3, the method returns 1 and the results are the same; 40000 gives 32767. |
| R2 | One bound holds for the whole range: the greater of 8192 and n / (4p), rounded down. A piece longer than the bound is cut into four, at q, h and h + q from its start, with q = length / 4 and h = length / 2 rounded down. A piece within the bound is sorted by the sequential sort. | Given P2 (D; `infer.txt`: the only one of 18 candidates that explains all 204 observations). Own Runs with 22 values of p. |
| R3 | The first two quarters are merged, the last two are merged, then the two halves. | Given P3 (D). |
| R4 | A merge with an input longer than the bound is cut in two. The longer input, the left one if both are equally long, is cut before its item with index length / 2. The other one is cut before its first item that is not below this item, found by bisection with the lower middle: the item is the first operand, and an answer <= 0 moves the upper end to the middle, any other the lower end behind it. The lower parts are merged and the upper parts are merged. | Given P3 (D at 16385, 16386, 32769; several p at 141421 and 200000). Own Runs: the digest of the compared pairs holds the operands and their order. |
| R5 | A merge with both inputs within the bound compares the first item left on the left with the first one left on the right, in this order, and takes the left one for an answer <= 0. When one input is used up the rest of the other follows without comparisons. | Given P4 (D). Own Runs, as for R4. |
| R6 | A failure of the comparator, or the report of a broken contract by the sequential sort, ends the sort and is handed to the caller. | Given P5 (I). What the array holds then is not determined and is given up. Sometimes the JVM does not return at all after a failure in a part; nothing models that, and the crate returns the failure. |
| R7 | If the answers of the comparator depend on when it is called, the result of a range that is sorted in parts is not determined. | Given P7 (I, ordering 8). The two `checked_` functions return None for such an ordering if, by R1, the range is cut. |

R1 to R5 say which comparisons are made, and with which operands, but not in what sequence: independent parts
run at the same time in the JVM.

## Decisions that no observation forces

- If several parts fail, the failure of the leftmost part counts, for any number of threads. After a failure in a range that is cut the
  elements are where they were at the start.
- The recursion follows R2 and R3 directly. Tags and workspace are two buffers of the same length, and every sorted piece says in
  which of them it is. R5 copies what is left of one input without comparisons, and items before the first one taken from
  the right input stay where they are. So a merge writes only the places between the first item from the right and the last from the
  left. If these are at most half of the places they are copied back and the piece stays in its buffer; otherwise the rest is
  copied too and the piece changes over. The comparisons are those of R4 and R5 in either case.
- If a cut of R4 leaves one part with items of one input only, these are in place already, and only the other part is merged on.
- Threads are shared through a counter of free seats that is asked at every division (R2, R4). The task that ends first
  frees its seat, so a late division can use it. The counter decides where a task runs and nothing else.
- `parallel_sort_by` sorts 32-bit tags and moves every item to its place by swaps at the end. The size of the tags follows from
  the memory limit of the specification (one index per element for tags and workspace together) and Java's greatest array length.
- That last step looks for places which no item crosses. Between two of them that are close together it follows the cycles of the
  permutation, in all other parts it fills the places in turn. Parts between such places are independent and share the threads.
  This changes speed only: the final order is given by the tags.

---

# Parallel object order, model P1

Observations apply to the reference Temurin 17.0.21.1+2 on Linux x86-64. They describe results, without assuming a particular schedule of JVM work.

P1. Inputs are relative positions, comparison results, range length n and the observed common pool parallelism p. With p=1 or n<=8192 use the sequential model S1 in ../04/MODEL.md. In Splits.java (D), the adjacent directed comparisons of all-equal tags cover the entire array in those cases. With p>=2 and n=8193 the holes start at 2048,4096,6144. D varies padding and inserts yields. probe/infer.py compares output signatures across heap sizes, CPU counts, locales, separate VMs and an interpreted subset. The property fixes p independently of the number of CPUs. P1 is for a fixed answer per directed pair. A counter or other shared state can make calls depend on timing.

P2. Compute one bound for the whole range, the greater of 8192 and the integer quotient n/(4p). Repeatedly split a piece longer than the bound into four parts with interior cuts at q, h, h+q relative to its start, q=floor(length/4), h=floor(length/2). D all-equal lengths 8193 through 8196 distinguish the rounding conventions. At 32769 only the last quarter subdivides. The fit in evidence/infer.txt compares 18 rules and finds this one matches all 204 observations. Sort each remaining part independently by S1. For p=1 use the entire range as bound. A zero supplied by a non-Java caller uses the same fallback.

P3. Merge quarters 1 and 2, merge 3 and 4, then merge their outputs in that order. While either input of a merge exceeds the bound, select the longer input (left for equal lengths). Cut before the item with index floor(length/2) on that side. Locate the first item on the other side that compares at least as large, by binary search with the selected item as first operand and floor midpoint in a half-open interval. A result <=0 keeps the midpoint as possible boundary and discards it from the next probe interval. Merge the two prefixes and the two tails independently and concatenate. D length 16385, mode 0 shows right tag 12288 against 4096,2048,...,0 and a drop at position 4096. At length 16386 the search starts with left tag 4096 against 12289. Mode 1 instead moves the lower bound up, and modes 5 and 6 give interior cuts. D at 32769 and above shows the same process on the partially reordered halves. Comparing D across p=2,3,4,8,16 at 141421 and 200000 distinguishes a common bound from a fixed size for merges.

P4. Once both lengths are within the bound, compare the left and right heads in that order and select left on <=0. Copy a lone remainder. D all-equal and monotone probes, for example pairs 0,12288 then 1,12288 after the search at 16385, distinguish this from taking right on equality. P3 can put an equal right prefix before equal left items. At 200000 equal keys, D finds 0 drops for p=1, 2 for p=2, 3 for p=3 or 4 and 4 for p=8 or 16.

P5. A comparison error is passed to the caller. An S1 contract failure is reported as in S9. The comparison order of independent pieces is unspecified. If several fail, retain the leftmost failing computation, a Rust policy. Interruptions.java (I) varies the error site and scheduling. Some broken orders and throws do not yield a Java result before a deadline, including the subtraction pilot in evidence/stall.log. No rule predicts a JVM wait. The Rust call returns the detected error. A comparator driven by the global call number cannot in general be modeled from positions and p alone. See REPORT.md for counts, supported inputs and limitations.

P6. Implementation choices have no effect on the output for a deterministic comparator. Alternate between the result and a single equally long workspace, using unused workspace as sequential scratch. Share a thread budget among independent branches using scoped threads. If a thread cannot start, do its work locally. Use swaps along the resulting permutation for the convenience call. On failure leave that caller's input alone as permitted by unit 05. A thread budget of zero runs on the calling thread.

P7. The ordinary interface assumes the outcome is independent of interleaving. A separate checked entry point lets a caller declare that the order depends on timing. Return None for that declaration only when the input actually uses parallel decomposition (P1). Keep the prescribed functions available with no extra parameter. A black-box closure cannot report how it would behave under all unobserved schedules. Evidence includes I mode 8 and the distinction in the unit 05 domain between deterministic broken orders and orderings dependent on timing.

P8. Space accounting follows the unit 05 bound and the Java range limit of 2^31−1. Each tag in the convenience call fits in u32. Two u32 buffers together use one native index per item on x86-64. The position-returning interface uses a native index result and one extra native workspace. The ordering operations use only copies of tags and calls to the comparator. Thus the representation cannot change any branch of P1–P4. The sequential run list and recursion depths are bounded in the stated domain (S3–S4, P2–P3).

---

## What was compared with the JVM

Reference: Temurin 17.0.21.1+2, Linux x86-64. With orderings that keep their contract the final order of 57,880 recorded sorts
with 1.2 x 10^10 elements was the same: every length from 0 to 40,000, 2,000 lengths up to 10^7 and 20 up to 10^8, with a
parallelism of the common pool from 1 to 256. In 15,400 sorts of another generator, 6,600 of them on keys nearly in order, the
final order, the number of comparisons and a digest of all compared pairs agreed.

With orderings that break their contract or fail, 288 recorded and 2,640 further runs agreed: the order, the failure of the
comparator or the `IllegalArgumentException`. In 414 of them the JVM did not return before the deadline; this module
always returns a failure there. Each further run was made with 1 thread and with 2 to 8, without a difference.

Not covered: the content of the array after a failure in a range that is cut, orderings whose answers depend on the time of
the call, more than 10^8 elements, a parallelism above 256.

The sort of a part is that of [object_sort](object_sort.md), which is S1 in the second part.

## Origin

The first author derived the rules of the second part from recorded sorts. The module was then written anew by a second author,
who had these rules, the recordings and the specification of the unit, and neither the source nor the class files of OpenJDK nor
the earlier module.

The second author believes to remember that `Arrays.parallelSort` uses fork-join tasks that cut into four and merges that cut by
bisection, with a smallest piece of 8192, which is also what the rules say. It says that it wrote from the rules: plain recursion
over slices with scoped threads and a counter of free seats. Like the earlier module it has tags of 32 bits, one workspace and swaps at the
end, because the memory limit of the specification leaves little else; the recursion, the sharing of the threads and the last
step are its own. This is the author's own statement and cannot be verified.
