<!-- Rules of `src/object_sort.rs`, clean-room unit 04, second writing: sorting objects (java.util.Arrays.sort, Collections.sort, List.sort). First part: the account of the author of this module, which applies the rules of the second part. Second part: the rules and
experiments of the first author (`given/MODEL.md` in the first part). MODEL.md in the comments of the code is the second part. `evidence/`,
`probe/`, `given/` and REPORT.md belong to the evidence archive of the project, which is not part of this repository. -->

---

# Object sorting by original position

I used the numbered observations in `given/MODEL.md`. Experiment names below
refer to the supplied recordings in `given/evidence/`. E01 reports matching
calls, outcomes and contents across the entry points in scope. This lets both
public functions use one computation on indices. I treat the comparison as a
sequence of requests. Every request can have a new answer, including an error.
I never cache an answer, negate a comparison, or swap its operands to infer a
result.

## Constructing the runs

* **R1 and R2** (E02, E08, E06 throw). Zero and one elements are already
  finished. Scan the first run before allocating an index array. The
  unvisited suffix is still in original order, so I can compare original indices
  directly, newer first. The first sign test selects strict descent or
  nondecrease. A change ends the run before the index that caused the change.
  Wait until all these comparisons have succeeded before reversing a descent.
  A lone last index needs no sign test. I use separate loops for the two
  directions so that each step tests just the relevant sign.
* **R2 and R14** (E02, E06 throw). The first scan can completely determine
  the result. On error the layout is original. A complete run gives either
  the original or the reversed layout. In those cases `sort_order` generates
  the appropriate range directly, and `sort_by` either returns immediately
  or reverses the slice. Otherwise both functions start with an identity
  mapping and continue from the first scan's end and direction. The first
  scan borrows the comparator. The session that processes the remaining
  work owns that same comparator, so the inner loops can call it directly.
  All changes to its state survive the move. No comparison is replayed.
* **R3** (E03). Take the bit length of the whole input, subtract five with
  a floor of zero, and divide the length by two to that power, rounding up.
  This gives the full length below 32 and the required five-bit ceiling
  otherwise. I use this as a lower bound, capped by the remaining length.
  Below 32 all positions belong to the first run after insertion, so I
  finish it directly and skip the merge bookkeeping.
* **R4** (E02, E12c, E06 throw). For each extra position, find how many
  indices in the current run will precede it. Bisect the half-open range of
  candidates, rounding down. A nonnegative answer to new versus old puts the
  middle index on the preceding side. R3 bounds the number of preceding
  indices by 31. After each probe at most half of the candidates remain,
  so five probes suffice. Stop earlier as soon as the interval is empty.
  After a successful search, do nothing for distance zero, swap adjacent
  positions for distance one, or shift the intervening slice for a larger
  distance. A repeated pair at the run boundary still gets a fresh call.
* **R5** (E04 states, E09). I store just the boundaries of the pending
  runs, starting with zero. This avoids maintaining separate lengths
  and offsets. Read consecutive differences from the right as
  C, B, A, Z when available. If A is shorter than C, the test A <= B+C is
  automatically true, so choose A and B immediately. Otherwise choose B and C
  when B <= C, A <= B+C or Z <= A+B. Also choose B and C if all input has been
  scanned and no test applies. Erase the shared boundary of a joined pair
  and decide again. This combines the final draining of the row with the
  normal decisions. Only the last two interior boundaries can be erased.
  The boundary vector starts with room for 16 entries to avoid repeated
  growth on ordinary inputs. It can grow for deeper rows.

## Locating cuts

* **R6 and R7** (E02 interleaved runs, E05, E12a/b). In a search the key
  always goes first in the call. A cut counts the elements to its left in
  array order. When searching A for a key from B, count an element on the
  left if the answer is nonnegative. When searching B for a key from A, the
  answer must be strictly positive. Hence ties keep A before B.
* I use probes one, two, four, eight, ... positions from the chosen end,
  counting its first position as one. Each probe excludes itself and one
  side. Stop on the first answer across the cut or when the next probe is
  outside the run. Let d be the one-based distance that stopped this
  process, and m the length. The preceding distance was d/2, rounded down
  to zero if this was the first probe. Only offsets from d/2 inclusive to
  min(d-1,m) exclusive remain to check. From the back I subtract each bound
  from m and exchange them. This computes the open gap once, after probing.
  Finish by bisection in increasing array coordinates. Bounds shrink even
  under contradictory answers.
* **R8** (E05, E10a). Find the cut for the first B in A from the front.
  Skip the prefix of A. If any A remains, find the cut for the last A in B
  from the back and omit the suffix of B. Stop if either remaining part is
  empty. Save the shorter part in a reusable vector. Saving A, including a
  tie in length, means writing forward. Saving B means writing backward.
  The first write takes the nearest element of the unsaved part without a
  further call.

## Writing a merge

I chose one window over the trimmed slice so that both directions share
the stopping and threshold decisions. I specialize only the direction at
compile time. The saved storage keeps its capacity between joins to avoid
reallocating for each one. I initially reserve up to half the input,
capped at 512 indices, and grow as necessary. The two remaining counts
determine the next output and both sources. In a forward merge, unread
elements are suffixes of their sources and the unfilled
output is a suffix too. In a backward merge these are prefixes. Thus the
unread part in the array is separated from the writing end by exactly the
remaining saved count. I use overlap-safe slice copies for blocks in the
array. A block keeps its array order even when taken from the back.

* **R9 and R6** (E05, E07a). Start the sort with a streak threshold of
  seven. After the initial write, count consecutive wins from the same
  source, starting at zero. Ask B versus A. A negative result picks B at
  the front and A at the back. Otherwise take the other source. Stop
  comparing singly when the streak reaches the current threshold. I keep
  the two current original indices in local variables. Only the winning
  side needs to load a new index. Each branch increments its own count and
  clears the other one. R12 is checked before loading the next index.
  Reusing an index is valid even with a stateful comparator because each
  pair is still compared by a new call.
* **R11** (E05, E07b). At the writing end, search A with the next B, place
  the resulting block from A, then that one B. Keep the key index during
  the search and write it directly if R12 allows. Repeat with A and B
  exchanged. Use the cut itself as the block length at the front and the
  length minus the cut at the back. Only the two block lengths count
  towards the decision to repeat, even if one block has length zero.
* **R10** (E07c/d). If the merge ends during any of the four
  placements, skip the threshold update. Otherwise, if either block reached
  seven, lower the threshold by one down to one and repeat. The streak that
  led here still meets the reduced threshold. If both blocks were shorter,
  raise the threshold by one and count single wins from zero. Keep this
  threshold between merges.
* **R12** (E05, E10). After each placement check for an empty unsaved
  part or only one saved index. In either case the remaining unsaved
  indices can all be placed first in the direction of travel, followed by
  all remaining saved indices. No comparisons are needed.
* **R13** (E10b). A block may consume the entire saved part. Detect this
  after writing it, before any other write. The unplaced part is now in
  its own slots. Return `IllegalArgument(CONTRACT_VIOLATED)` with the
  specified message “Comparison method violates its general contract!”
  No other inference about a comparator's consistency is necessary.
* **R14** (E06 throw, E10c). Propagate an error at the call itself with
  its payload. All writes go straight into the index vector. Discard the
  saved copy without further writes. A failed search leaves its entire
  prospective block unwritten.

## Interpretation checks

* E12b resolves the direction of rounding in R7. For length 40, after
  offsets 0, 1, 3, 7, 15, 31 from the back, the next offset is 35.
  The same situation from the front gives 36. I bisect in increasing
  array coordinates in both cases.
* E02 at length 32 shows the tie tests in the two R8 searches. The first
  search visits indices 0 and 1 for key 16, while the second visits 31
  and 30 for key 15. Operand order follows the key, independently of R9.
* R14's description of missing elements could suggest that saving a run
  removes it immediately. In E10c at merge call 3 with A of length 40,
  only A's first element is missing and only B's first element occurs twice.
  I keep every old slot until a write reaches it. The full contents at
  call 5 in both directions agree with that interpretation.

## Applying the indices and bounds

I chose to make `sort_by` compare the original items and apply the final
indices even on failure. Up to 64 items, the order and inverse map use
local arrays with a slice of the required length. This avoids allocating
either map for the common short calls. Only `sort_order` has to return an
owned vector. For longer inputs I allocate the working maps as needed.

Under R14 a comparison error can leave repeated indices. In that case I
count the uses of each source and put a clone in a distinct unused slot
for each extra occurrence. There are exactly as many unused slots as
extra occurrences. Redirecting those occurrences to the new slots gives
a permutation. If every index already occurs once, no cloning is needed.
This includes successful sorts and R13 failures.

Whenever the first scan leaves more work, I apply the resulting indices
in destination order. For each unfinished position `i`, `order[i]` gives
the current slot of the item needed there. The inverse map `destination`
gives the position that needs each slot's occupant. Let `from = order[i]`.
If `from == i`, the item is already in place. Otherwise I swap slots
`i` and `from`. The displaced item is now at `from`, so I update the
entry for its destination in `order` and the inverse entry for `from`.
The finished prefix is never consulted again. Placement takes linear
time, makes no comparisons and uses one additional index per item.
On a comparison failure I reuse the buffer that counted source uses.

Each run consumes input and each join removes a boundary. Counts never
exceed the slice length. A search probe only doubles while it fits in a
run. On the specified 64-bit target the largest length is 2^31 - 1, so
the next power of two, midpoints and sums of run lengths fit. Even bounding
the number of threshold increases by one per output position per merge
gives less than 2^62 increases. Each continuing round places at least two
indices and each single step places one. Neither termination nor the index
bounds require a consistent comparison. The result vector, saved storage,
boundaries and the inverse map use linear space in total.

---

# Unit 04: how the JVM sorts objects, as far as a comparator can see it

Reference: Temurin 17.0.21.1+2, x86-64 Linux. Sources: the prose of Tim Peters' listsort.txt (below: LS) and the experiments E1 to E12.
Each experiment is a program in `probe/src` (or `fit/`), its raw output is in `evidence/`. No rule rests on LS alone: where the JVM differs
from LS, the recorded comparisons decide (R3, R5, R14).

The rules can be reached from the logs alone. For every number, "Derivation" says how; "Rejected" names the neighbouring values that were tried
systematically and an input that rejects them (all of them are in `evidence/E11-scan.txt`, one line per value).

Words: *run*: a stretch of the array in order. A and B: two neighbouring runs to be merged, A in front. "x : y" is the call compare(x, y).

## What the answer depends on

- Only on n and on the answers to the comparisons; of an answer only the sign (relation to 0) matters. E1: three fresh JVMs and `-Xint`
  give the same; E7, E9, E10, E12 repeated the same way, E9 also with one processor, another language and time zone. Ordering 11 of the tests
  answers with the extreme ints.
- `Arrays.sort(Object[])`, `Arrays.sort(T[], Comparator)` (also with null and with `Comparator.naturalOrder()`), the range forms,
  `Collections.sort` with and without comparator, `ArrayList.sort` (also with spare capacity) and `Arrays.asList(..).sort` make the same calls, end
  the same way and leave the same content (E1, 16,992 sorts through each). `ArrayList.subList(..).sort` and `LinkedList.sort` make the same calls
  but keep their old content after a failure.

## Rules

**R1.** n < 2: no comparison, no failure. (E2)

**R2. Natural run.** From the start s of the rest of the array: compare a[s+1] : a[s]. If negative, the run goes on while a[k] : a[k-1] is negative,
and is then reversed; else it goes on while a[k] : a[k-1] is not negative. A single last element is a run without comparison. (LS "Runs"; E2: "asc", "desc",
"desc with a tie"; exhaustively for n <= 8 by E8.) The reversal happens only after the comparison that ended the run: if that throws, the content is
unchanged (E6, mode throw).

**R3. Least length.** n < 32: the whole array becomes one run by R4. Else a natural run shorter than m is extended to m elements (or to the end of the
array), where m is the number formed by the five leading bits of n, plus one if any other bit of n is set; m is 16 to 32.
*Derivation:* E3 reads m from the log for a given n (the insertions stop after m elements). It was tabulated for every n from 3 to 3,000,000 and for 200,000
values up to 268,435,456; the rule in words was compared with each, no deviation. n = 31 never shows a second run, n = 32 has m = 16. LS describes the same
rule with six bits and 64: rejected by every n from 32 to 63.

**R4. Extending a run.** The elements behind the run are inserted one after the other. For p sorted elements the place is sought by x : a[(lo+hi)/2]
(rounded down) from lo = 0, hi = p; negative: hi = middle, else lo = middle + 1. (LS "BINSORT"; E12 [c]: every n from 3 to 31, every p, every place: 4,930 insertions.)
The element moves after its search is complete (E6, mode throw).

**R5. Order of the merges.** Found runs are kept in a row; let the lengths from the right be C, B, A, Z. After each new run, repeat: if B <= C, or A <= B+C,
or Z <= A+B, merge: A with B if A < C, else B with C. If none of the three holds, look for the next run. After the last run merge what is left from the right.
*Derivation:* `evidence/E04-states.txt` rebuilds the pending runs of 49,330 sorts from the recorded merges, without a model, and tabulates about 813,000 decisions: in
all states in which none of the three relations holds the JVM did nothing (404,232 times); in all others it merged. The relation Z <= A+B, which LS does not mention, was
the only reason 301 times, and there was always a merge. The margins tell the exact limits: a relation that fails by 1 gives no merge, equality gives one. E9 moves Z one by one across
A+B in five settings with everything else fixed: the merge appears exactly at Z = A+B. Which neighbour: A < C: always A with B (47,666 times); A = C or A > C: always B with C.
*Not needed:* a run Y below Z. The relation Y <= Z+A never occurs in the table, and cannot: let all relations hold in the row before a new run is added. A merge changes only
the last two lengths. A relation between three runs that are all older than these is untouched, so the first one that can fail is the one for Z, and it is checked. For the same reason
"from the right" at the end is no additional rule: then A > B+C >= C, so A < C never holds.
*Rejected:* E4 with `fit/mergeorder.py`: without the look at Z 299 of 49,330 sorts are wrong; with A < B+C instead of A <= B+C, B < C instead of B <= C, or A <= C instead of A < C, more than 4,000.

**R6. Ties.** Every comparison between runs has the element of B as the later one: B's element goes behind equal elements of A, A's in front of equal ones of B. (LS "LEFT OR RIGHT"; E6)

**R7. Search.** To find the place of x in a run of m elements, beginning at one end: x is compared with the elements number 0, 1, 3, 7, 15, ... (2^i - 1) from that end, as
long as they exist, until the place is passed; then with the middle (lo+hi)/2, rounded down in the direction of the array, of the stretch in question. x is always the first operand.
(LS "Galloping", "Galloping Complication"; E12 [a], [b]: every length from 32 to 600 and every place: 360,177 searches.)

**R8. Beginning of a merge.** First B's first element is sought in A, from A's front: the elements before it stay. If that is all of A, the merge is over. Then
A's last element is sought in what B has, from B's back: the elements behind it stay. If nothing of B is left (possible only with a broken ordering), the merge is over.
Of the two parts left, the shorter is put aside; A if they are equally long. If A is put aside, the array is filled from the front, else from the back. The first element to be placed
(B's first, resp. A's last) is known from the searches and is placed without a comparison.
(LS "Merge Memory"; E5; E10 [a] shows at which end the third comparison works for |A|-|B| = -2..2. Rejected: B aside for equal lengths, E11 `lo_when_equal`.)

**R9. Pairwise mode.** The next element b of B is compared with the next element a of A, always b : a; negative: b is the smaller. It is counted how many elements in a row came
from the same run; the count starts at 0 whenever this mode is entered. When it reaches W, the block mode follows. W is 7 at the beginning of a sort and is kept from merge to merge.
*Derivation of 7:* E7 [a]: the log shows single steps b : a5, b : a6 ..., then the distances of R7; the start of these distances is unique, the single steps before it are 7.
Rejected: 0..6 and 8..24 (E11 `init`), a fresh W for each merge (`per_merge`).

**R10. How W changes.** Whenever a round of the block mode (R11) is followed by another round, W falls by 1, but not below 1. When the block mode is given up for the pairwise mode, W rises by 1.
*Derivation:* E7 [c] measures W after the block mode was given up, for every W from 2 to 24 before and every number of rounds R from 1 to 24: the table is max(W-(R-1), 1) + 1.
E7 [d] measures W in the next merge if a merge ends in the block mode after R complete rounds, at each of the four places where it can end: max(W-R, 1). Both tables are the same for both
directions. This is what LS says in words ("the longer we stay in galloping mode, the smaller min_gallop gets", "whenever the gallop loop doesn't pay, min_gallop is increased by one",
"can fall to as low as 1").
*Rejected:* E11 changes one number at a time over wide ranges, then all together (167,580 settings). Two settings explain every recorded sort. They are one function written in two ways:
fall by 1 only before another round, rise by 1, lower limit 1 (the form above); and fall by 1 after every round, lower limit 0, rise by 2: max(W-R, 0) + 2 = max(W-(R-1), 1) + 1.

**R11. Block mode.** One round: b (next of B) is sought in the rest of A by R7 from the end at which the merge works; the elements of A found are placed as a block, then b. Then a (next of A) is sought in
the rest of B in the same way; block, then a. Another round follows if at least one of the two blocks had 7 or more elements.
*Derivation of 7:* E7 [b]: for every pair of block lengths from 0..12 x 0..12 the log shows whether another round follows: exactly if one of them is at least 7. Rejected: 0..6 and 8..24 (E11 `stay`).

**R12. End of a merge.** It ends as soon as the run that was not put aside is used up (the rest put aside fills the places left), or exactly one element put aside is left (it goes to the far end, the rest
of the other run in between, without a comparison: R8 has shown that it belongs there). In both modes this is examined after every placed element or block. (E5; E6; rejected: going on with one element left, E11 `one_left`)

**R13. IllegalArgumentException.** Message "Comparison method violates its general contract!". It is thrown if and only if a search of the block mode finds all elements that are still put aside to lie before
its place, so that none is left. It is noticed when the block has been placed: the array then holds every element once.
*Derivation:* E10 [b]: a script makes one search find k of m elements, for every m from 2 to 12 and every k; k = m throws, k < m does not, in both directions. The pairwise mode stops at one element left and can
never leave none. The condition does not contain n. E6 and the tests: every exception predicted, none predicted wrongly (counts in REPORT.md). Rejected: no exception in one or both directions (E11 `iae`).

**R14. A comparison that throws.** Everything stays as it is at that moment. During R2 and R4 this is a permutation of the input. During R9 and R11 the elements put aside are not copied back: so the array lacks
the elements put aside and not yet placed, and holds as many elements of the other run twice. LS says that such elements must be copied back; the JVM does not do it.
*Derivation:* E10 [c] lists the missing and the doubled elements for a throw at every comparison of a merge. E6 mode throw: copying back is rejected by 4,517 of 20,000 sorts, not copying explains all.

## Complete for short arrays

E8 goes through every possible sequence of answers, whether an ordering could give them or not: with three answers (-1, 0, 1) for n <= 6, with two (-1, 1) for n <= 8. Log, outcome and content of the
crate equal the JVM's in all 109,951 leaves. The four elements of `SubstitutionMatrix` are therefore settled for every comparator, also one that answers differently each time.

---

## What was compared with the JVM

Reference: Temurin 17.0.21.1+2, Linux x86-64. For each sort every call of the comparator with both operands in order, the
outcome with its message, and the content at the end or at the failure. 51,821,667 sorts, no difference: every length from 0
to 3000 with 12 orderings and 8 shapes, 100,000 random lengths up to 100,001, 320 arrays of up to 10,000,003 elements, a
comparison that throws at every call for every length to 300, null elements, ranges, `Collections.sort` and `List.sort`,
strings with nulls, and every sequence of answers for up to 6 elements (three answers) or 8 (two answers). For strings the
calls cannot be seen, only the outcome and the content.

Not covered: more than 10,000,003 elements, comparisons that panic, other processors and systems than x86-64 Linux.

## Origin

The first author derived the rules below from recorded sorts. The module was then written anew by a second author, who had
these rules, the recordings and the specification of the unit, and neither the source nor the class files of OpenJDK nor
the earlier module.

The second author names what it knows from training: the concepts of this kind of sort, "natural runs, binary insertion,
run-length balancing, shorter-run buffering and exponential searching". It says that it did not use remembered code, names,
decomposition or statement order, and that it cannot exclude an unconscious influence on general terminology. This is the
author's own statement and cannot be verified.
