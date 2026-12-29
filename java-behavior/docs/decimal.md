<!-- Rules of `src/decimal/`, clean-room unit 06: decimal text of float and double. The part between the lines is the
author's model document (MODEL.md in comments). `evidence/`, `probe/` and REPORT.md belong to the evidence archive of the
project, which is not part of this repository. -->

---

# Unit 06: model of the decimal texts of Java 17 (Temurin 17.0.21.1, x86-64 Linux)

Every rule names its support: a document, or a probe in `probe/` with its output in `evidence/`.
Notation: x = c * 2^q is the exact positive value, c the integer significand (for normal numbers with the hidden bit),
E2 its binary exponent, ulp = 2^q, h = ulp / 2. "Place n": the n-th significant decimal digit. At a place, Q is the
integer made of the digits of x down to there, r in [0, 1) the rest, and h is measured in units of that place.

## A. Double.toString, Float.toString

A0. The text depends on the bits only. *P01 in three fresh JVMs and with -Xint: same checksum; ENV-locale.*

A1. Layout: NaN, Infinity, sign (also of -0.0), 0.0; decimal notation for 10^-3 <= |x| < 10^7, else one digit, a point,
   at least one digit, `E`, exponent. *Javadoc of Double.toString. No rounding of digits crosses the two limits.*

A2. Digits come from a digit generation as Steele and White (1990) describe it: places are tried from the left, and the
   first one is taken where r < h ("low") or r + h > 1 ("high"). "Low" is strict everywhere. "High" is strict while the estimated power of ten (A6) is
   at most 26, and includes equality, r + h >= 1, from 27 on; it then prints a decimal that lies exactly between two doubles, and reads back as
   the neighbour if c is odd (first seen for the bits 456e8ac7e28c0b5d, 2.953851871166464E26). Equality is possible for whole numbers only, where 5^z divides 2c + 1 or 2c - 1.
   *an02 on P01 (81880 values over all exponents). Equality: P10 constructs 1421387 doubles exactly on the boundary, for every E2 from 54 to 131 and
   every possible place; an08: low never accepted; an09: high never accepted up to p = 26, always from an estimate of 27 on (368 groups of exponent, power and place).
   The switch lies within E2 = 86; P11 brackets it between the significands 5749451391601562 and 5749451440429687, two neighbours among the boundary
   values; the estimate of A6 puts it at 5749451434785452.4.*

A3. For a power of two (c a power of two, also among the subnormals) h is halved on both sides, though the gap above
   x is the full ulp. This makes texts up to six digits longer than the shortest. *P02 (all 2098 powers): distances up to
   0.4985 h stop, 0.5029 h and more go on (an06).*

A4. At that place the nearer of Q and Q + 1 is taken; a tie (r = 1/2) goes to the even digit.
   *an06: 461 of 461 ties in 1.1 million sampled values; family 57 of Bulk.java consists of ties only.*

A5. At least two places are tried, so a single digit is never accepted early: 4.9E-324 though 5E-324 would do.
   Matters only below 1000 units of the smallest subnormal. *P05: raw values 1 to 100000.*

A6. The places are counted from an estimated power of ten, and just below a power of ten the estimate is one too high: the first digit
   is then a 0, which is dropped but counts as a place for A5 and sets the scale for A8. The estimate that fits all observations is the one in Gay (1990), the tangent at 1.5:
   log10 x ~ log10 1.5 + (f - 1.5) / (1.5 ln 10) + E2 log10 2 with x = f * 2^E2, 1 <= f < 2.
   *It gives one too many for the double raw values 2 and 20 (printed 1.0E-323 and 1.0E-322, one digit accepted) and not for the
   float raw value 7 (9.8E-45), as seen in P05 and the run over all floats; and it passes 25 at 9.5826236E24, where the floats of A8 begin.*

A7. Integers. If q >= 0 and x < 2^63 (double: E2 52..62; float: E2 23..62) A2 to A6 do not apply. The text shows the
   integer x after rounding away its last z digits, 10^z being the largest power of ten <= ulp / 4 (z = 0 if ulp < 4),
   then without trailing zeros. A half cannot occur, since 2^q divides x. *an04 on P04 for double: z = 0 for
   E2 52..57, 1 for 58..60, 2 for 61..62, 66000 of 66000 values; P08 for float (A-float-integer-digits): z = 0 to 11, 40 exponents
   with 20000 values each. At E2 = 63 no z fits, and A2 fits again.*

A8. Large values around 10^25: although Q + 1 is nearer, the last digit is rounded down if (r + h) * 2 * 5^26 >= 2^63.
   Places: double E2 = 84 with 17 digits (2.7 % of the values of this exponent); float E2 = 85 with 8 digits (about a tenth of the values of this exponent);
   float from 9.5826236E24 to below 10^25 (E2 = 82, 8 digits; E2 = 83: only 2^83).
   Explanation, found by dividing the measured limits by the scale: the test "high" is formed as (r + h) * s in signed 64-bit
   integers with s = 2 * 5^p, p = 26 the estimated power of ten of A6; past 2^63 it is lost, and "low" alone decides.
   *Double: P07 with 3 * 10^8 values in three JVMs and -Xint; in units of 2^9 / 10^9 the limit is 2^62 / 5^17 - 2^22 = 1850325.1, and 1850325 is the largest residual
   rounded up, 1850326 the smallest rounded down; every residual above 1840000 was seen. Float: P09 with an07: limit at E2 = 85 computed 0.7890071 of the last place, measured between
   0.7890070 and 0.7890072; begin at E2 = 82 computed at significand 16623202.1, measured between 16623200 and 16623204; then
   all 2^32 values.* No other exponent shows a deviation from A2 to A7: see the counts per exponent in REPORT.md.

A9. Shortcut in the code, a consequence of A2 to A4 and not a new observation: if r / 10^4 (r an integer) rounds to x and 10^-3 <= x < 10^7 (float: < 1024),
   the text is that of r / 10^4. Multiples of 10^-4 are further apart than the ulp there, so no other one and no shorter decimal lies within h; r / 10^4 is never exactly at the distance h,
   and never differs from x if x is a power of two, because 10^4 has only four factors 2.

Arithmetic in the code: Giulietti's Schubfach paper. With k = floor(log10 2^q) the open interval (x - h, x + h) holds at
most one multiple of 10^(k+1), and if none, a multiple of 10^k. That multiple of 10^(k+1), without its zeros, is what A2 to A4
give; A3 is the same with c doubled and q lowered by one. Products with a 128-bit ceiling of 10^-k are exact enough:
`mindist.py` computes by continued fractions the smallest distance of n * 2^q / 10^k from an integer over all q and
all n <= 2^56 + 2: 2^-66.2, against an error below 2^-68.

## B. Formatter

B1. A float is widened to double first (0.1f with %.10f gives 0.1000000015). *P20.*
B2. Digits are those of Double.toString, not those of the exact value, rounded half up at the asked place; places behind the last digit
   are zeros. *Javadoc of Formatter ("round half up", "zeros may be appended"); P20: 1.005 with %.2f gives 1.01; `L-B` on exact boundaries and +-1 ulp.*
B3. %e: one digit, the precision, sign and at least two digits of exponent. Zero: exponent +00. *Javadoc; P20.*
B4. Sign, parentheses, grouping by three, width: Javadoc. Zero padding stands between sign and digits and gets no separators
   (0001,234,567.89). Precision absent: 6. *P20, `L-BW`.*
B5. %g: precision 0 counts as 1. After rounding to that many digits, a value in [10^-4, 10^precision) and zero are
   shown as with %f with precision - (digits before the point) fraction digits, others as with %e. *Javadoc; P20.*
B6. NaN and infinity: padded with spaces also under the flag 0; NaN without sign and parentheses; upper case for E and G. *P20.*
B7. Exceptions, tested in this order: `-` or `0` without width; `+` with space, or `-` with `0`; `,` with e or E. The
   message of the second shows `^` behind `-` for upper-case conversions. *P21: all 64 flag sets, 4 widths, 4 precisions, 5 conversions, 11 values,
   in two orders of writing.*

## C. DecimalFormat

C1. Symbols are the same in the environments en_US.UTF-8, C, POSIX, C.UTF-8 and without LANG: `.` `,` `-` `%` U+2030, U+221E, NaN.
   *ENV-locale, P31 in two environments.* (The default charset differs: US-ASCII under C, so that U+221E and U+2030 are written as `?` there.)
C2. NaN stands alone, without prefix and suffix. A set sign bit takes the negative affixes: -0.0 gives -0, and -0.001 with two digits
   gives -0.00. *Javadoc; P31.*
C3. Percent and per mille: the double is multiplied by 100 or 1000 in double arithmetic, and the text is that of the product (0.07 gives
   7.000000000000001%); an overflow prints the infinity sign. *P31.* For long the product is exact.
C4. The digits of Double.toString are rounded at the last allowed fraction digit with the rounding mode of the format. *P30.*
C5. HALF_UP, HALF_DOWN, HALF_EVEN: if exactly the digit 5 is discarded, the exact binary value decides on which side of the half
   it lies, and only a true tie follows the mode: 0.125 gives 0.12, 0.005 gives 0.01. *P30; `L-C` on boundaries and +-1 ulp.*
C5a. Exception: if Double.toString gives a lone 5 in exponent notation ("5.0E-4" and smaller) and this 5 is the first discarded digit, the exact value is
   not consulted: HALF_UP and HALF_DOWN give one unit, HALF_EVEN zero. *P35: 78 cases of both signs; 23940 ties with more digits follow C5.*
   Only with the settings of new DecimalFormat() (grouping by 3 in use, at least 1 integer digit, 0 to 3 fraction digits, HALF_EVEN, no percent, point not
   always shown; prefix and suffix do not matter) C5 holds here too, so that 5.0E-4 gives 0.001. *P36: 3072 settings.*
C6. If the first nonzero digit lies behind the first discarded place the result is zero in every mode, also UP and CEILING, and without an exception for UNNECESSARY.
   *P30: 0.029 with UP and no fraction digit gives 0; P31.*
C7. Digits before the point: at least the minimum; fraction zeros are dropped down to the minimum; if nothing would be left, one 0 stands.
   For double and long at most 309 integer and 340 fraction digits. *Javadoc; P31, P33.*
C8. Patterns: grammar of the Javadoc. Added by observation: "#" before a point gives one integer digit unless a 0 follows the point; a pattern without
   digits on one side of the point always shows the point; without digits before it at least one fraction digit; an absent negative
   subpattern, and one with the same affixes, stands for "-" and the positive affixes. For "the same", `%`, U+2030 and `-` differ from
   their quoted forms, other characters do not: '%'0;%0 shows -5 as %5, 'a'0;a0 as -a5. *P33; P38 (found as 1 of 10^7 random patterns); P32 and P39: random patterns.*

C9. Shortcut in the code, a consequence of B2, C4 and C5: if x * 10^n < 2^43 is further than 2^-8 from a half, its nearest integer is the result for
   the three HALF modes, since the text and the computed product each differ from x * 10^n by less than 2^-10.

## D. BigDecimal

D1. valueOf(double) is the decimal of Double.toString with its number of fraction digits as scale: 1.0E7 has scale -6. *Javadoc.*
D2. new BigDecimal(double), setScale, round, add, toString, toPlainString: Javadoc. NaN and infinity: messages from P40.
D3. doubleValue gives the nearest double, ties to even. *The Javadoc leaves the rounding open; `L-D`: no deviation.*

---

## What was compared with the JVM

Reference: Temurin 17.0.21.1+2, Linux x86-64, locale en_US. No difference is known.

- `Float.toString`: all 2^32 values.
- `Double.toString`: 1.5 x 10^11 values. Among them are 10^10 random bit patterns, 10^7 values for each binary exponent,
  neighbours of powers of two and ten, all decimals of up to six digits, whole numbers, subnormals and ties.
- `Formatter`: `%f`, `%e` and `%g` with precisions from 0 to 20 on 1.3 x 10^10 texts, and flags and widths.
- `DecimalFormat`: 1.9 x 10^10 texts of 19 patterns and settings with all rounding modes, and 10^8 random patterns.
- `BigDecimal`: 6.8 x 10^8 results of `setScale`, `round`, `doubleValue` and the texts.

The values of `double` are a sample. Patterns of `DecimalFormat` with an exponent or a currency sign are refused at
construction. Other locales are not covered.

## Provenance: the author's own statement

From the author's report, without its remarks on the working environment. The full report is in the evidence archive.

### What I expected before the experiment

I am a language model. I can't rule out that JDK code was in my training data, and before the first probe I did have expectations about how such a conversion may be built. The rules forbid using
them as a source, so each rule was taken into the code only after its measurement, and with the values measured. This table says where an expectation came first, so
that a reader can judge the independence of each rule.

| Rule | Did the rule or a constant come to me before its experiment? | What the experiments reject |
|---|---|---|
| A1, B3 to B6, C7, D1, D2 | From the Javadoc, as intended | - |
| A2 digit generation | Yes: the papers named in the specification. The strict bounds were read off the data. Equality for "high" from an estimate of 27 on: no, it surfaced as one value in the run over 1.3 * 10^9 | shortest digits with inclusive bounds for even c (an03, an08); strict bounds everywhere (P10: contradicted in 367 of the 368 groups from E2 = 86 on) |
| A3 powers of two | In part: I knew that Java 17 prints some powers of two with too many digits. The halving on both sides came from P02 | the true gap (h below, 2h above): stops earlier than the JVM; the full h on both sides |
| A4 ties to even | No | half up, half down: 461 of 461 ties go to the even digit (an06) |
| A5 two places | In part: the text 4.9E-324 is in the Javadoc of Double.MIN_VALUE | accepting one digit: gives 5.0E-324 and 8.0E-323 for raw value 16 |
| A6 estimate one too high | In part: that a logarithm estimate can be one off is in the papers, and I knew Gay's formula with its constants. I tried it after the float data showed a start at 9.5826E24; it then predicted raw values 2 and 20, the float 7 and the switch in E2 = 86 | the exact power of ten; a limit at a fixed ratio below the power of ten (switches measured at 0.95826, 0.98775, and between 0.9809 and 0.9881) |
| A7 digits rounded away in integers | In part: I expected that large integers might be treated apart. The count per exponent was measured first (an04, P08), the formula fitted afterwards | ulp / 2 instead of ulp / 4 (E2 = 57 would lose a digit); ulp / 8 (E2 = 58 would keep all); truncation instead of rounding; the same count for float and double by E2 |
| A8 lost upper neighbour | In part: I had considered that numbers of fixed size might be used somewhere. No constant was known; see the derivation below | next section |
| B1, B2 | From the Javadoc | rounding the exact value (1.005 with %.2f) |
| B7 order and texts of exceptions | No (the `^` was a surprise) | the order written by the caller matters (P21 in reverse order) |
| C2, C3, C8 | From the Javadoc; details from P31, P33 | multiplying the decimal text by 100 (0.07) |
| C4, C5 | In part: I expected ties to be decided by the exact value; P30 set this against rounding the digits, and both alone failed | rounding the exact value; rounding the digits only |
| C5a, C6 | No | C5 for all values (P35, P36); true UP and CEILING for small values (P30) |
| Exception to C5a for the default settings | In part: I had expected a separate way for usual formats, without knowing for which settings or that it differs. It surfaced as a mismatch; P36 went through the settings | any single setting as the cause (3072 combinations) |
| D3 nearest double | Yes, as the natural hypothesis | - |
| A9, C9 | My own consequences of the other rules, proven in MODEL.md | - |

### Documents

- Javadoc of Java SE 17: Double, Float, Formatter, DecimalFormat, NumberFormat, RoundingMode, BigDecimal.
- Steele and White, "How to Print Floating-Point Numbers Accurately", 1990; Gay, "Correctly Rounded Binary-Decimal and Decimal-Binary Conversions", 1990 (estimate of the
  power of ten); Giulietti, "The Schubfach way to render doubles" (allowed by name in the rules common to all units). I worked from what I know of these papers and of the Javadoc; I fetched none of them.
- Picard 3.5.0: `picard/util/MathUtil.java`, `picard/arrays/illumina/CompareGtcFiles.java`, from
  https://raw.githubusercontent.com/broadinstitute/picard/3.5.0/src/main/java/picard/util/MathUtil.java and .../arrays/illumina/CompareGtcFiles.java

### Clean-room notes

- No page had to be closed. No JDK source, class file or decompiled code was opened, and no file of the products.
- One of my early probes ran out of memory inside a JDK method, and the JVM printed a stack trace with JDK frames on the console. It was not recorded in the evidence and nothing was derived from it.
- Causes named in MODEL.md (fixed-size overflow, Gay's estimate) are explanations fitted to measured limits. The measurements carry the rules, not the explanations.
- To see where time goes I looked at the machine code of my own crate, never at that of the JVM.
