<!-- Rules of `src/math/`, clean-room unit 01: elementary functions of java.lang.Math. The part between the lines is the
author's model document (MODEL.md in comments). `evidence/`, `probe/` and REPORT.md belong to the evidence archive of the
project, which is not part of this repository. -->

---

# Unit 01: model

Experiments E01-E12 are the files of `evidence/`; the commands are in `probe/COMMANDS.txt`. ulp = unit in the last place.

## What the JVM does (observations)

| No. | Statement | Support |
|---|---|---|
| O1 | The result depends on the arguments only. 10^7 arguments on each of 20 function/range lines give the same digest with default options, `-Xint` and `-Xcomp`, on two machines; on one of them also with `UseAVX=0,1,2`, `-UseFMA`, `UseSSE=2` (compiled and `-Xint`), one processor, another language and time zone. | E01, E02, E04 |
| O2 | `Math.log1p` and `Math.expm1` equal `StrictMath.log1p` and `StrictMath.expm1`, which the Javadoc defines as fdlibm 5.3. | E03 |
| O3 | `log10`, `log`, `pow`, `exp` do not equal `StrictMath` (3-30 % of the results differ). | E03, E10 |
| O4 | These four are the correctly rounded value in all but a small share of the cases (10^-8 to 2.3x10^-3, by function and range); the exceptions are 1 ulp off, in both directions. | E05, E06 |
| O5 | In the exceptional cases the true value lies close to the middle between two doubles. The random tests show errors up to 0.505 ulp (log10), 0.514 (log), 0.509 (pow), 0.522 (exp); `pow` with a base next to 1 and an exponent near 10^10 reaches 0.715. | E07, E08b |
| O6 | For log10 and log the exceptions crowd around x = 1, where the result is small. | E08 |

O4-O6 fit a method that carries a few bits more than a double and rounds once. They don't determine the method.

## Rules of the crate

R1 **Argument reduction of the logarithms** (Tang 1990, idea of the table of reciprocals). x = 2^k m; for m >= 1+106/256, m/2 and k+1
are used. The first 8 fraction bits of m select c = n/512. 1 + r = m c is formed in 64-bit integers, so r is exact; |r| <= 2^-8.
log_b x = k log_b 2 - log_b c + log_b(1+r). For x next to 1, c = 1 and k = 0, and nothing cancels.

R2 **Series and error of the logarithms.** log_b(1+r) is the Taylor series to r^8 (first stage) or r^9 (second stage of `pow`).
- First stage, double arithmetic. The leading terms are exact by splitting (Dekker 1971). Units of 2^-53 relative to r^2/2: square 1,
  polynomial 2.1, product 1, three additions 3; sum 7.1, i.e. 3.6 r^2 2^-53 < r^2 2^-51. Truncation r^9/9 is below 2^-59 of r^2.
  The remaining terms (rests of the constants, k <= 1074) stay below (|r| + |base|) 2^-76. Largest measured share of the bound: 0.55 (E12).
- Second stage, 128-bit integers with the terms from r^3 on in double arithmetic: relative error below 2^-68.1, absolute below 2^-75.6.
  Largest measured share, together with R4: 0.53 (E12).

R3 **Rounding test** (Ziv 1991). A stage's result is rounded only if every number within its error bound rounds to the same double.
Otherwise the next stage decides. So the outcome is the correctly rounded value as long as the bounds hold.

R4 **Exponential** (Tang 1989, table of 2^(j/256)). `pow(x,y)` = e^(y ln x), `exp(x)` = e^(x*1).
- First stage: y b - n ln2/256 with b, y and ln2/256 split so that the leading part is exact; |g| <= 2^-9.4; Taylor series to g^6.
  Rounding: 7.5 units of 2^-77 |z| in the products and sums with the rests, bounded by 2^-74 |z|; 10 units of 2^-73 from g^2 on,
  bounded by 2^-69; and |y| times the error of ln x. All times 2, because 2^(j/256) < 2. Largest measured share 0.48 (E12).
- Second stage: 2^z, z in units of 2^-116, relative error below 2^-68, plus ln 2 times the error of z.
- log 10, log 2 and log(Math.exp(1)) are constants with 127 bits, so these bases skip the logarithm.

R5 **Range.** The first stage only accepts |z| < 1019 ln 2. Beyond that, the integer stage rounds once to the width that a
subnormal result has. |z| >= 2048 (base 2) gives infinity or zero.

R6 **Last stage**: the same reductions in 256-bit integers; relative error of a power below 2^-215. An exact tie occurs only for
powers (e.g. squares of 27-bit integers). A value within 2^-199 of the middle is taken for the middle and rounded to even. That no
other power comes so close is not proved: with fewer than 2^128 argument pairs the expected number is below 2^-16.

R7 **log1p, expm1**: translation of fdlibm 5.3, `s_log1p.c` and `s_expm1.c`, operation by operation (O2).

R8 **Special cases**: the lists in the Javadoc of `Math.log10`, `Math.log`, `Math.pow`, `Math.exp`; confirmed for 44 x 44 special
operands of `pow` and 88 of the others (E05).

## Can a published method explain the remaining cases?

Tested on 2x10^6 recorded results per function (E09, E10):

| Method | Result |
|---|---|
| Correct rounding (CORE-MATH, this crate) | misses exactly the exceptions of O4 |
| fdlibm 5.3 | 0.3-30 % of its results are not correctly rounded, errors up to 1.9 ulp: ruled out for all four |
| Tang 1990, logarithm, tables of 2^4 to 2^12 entries | at least 768 results not correctly rounded, the JVM has 28: ruled out for every size |
| Tang 1989, exponential, the published 2^5 entries | 8915 results not correctly rounded, the JVM has 4470; 1626 in common: ruled out |
| the same with 2^6 to 2^10 entries | at most 1582 of the 4470 in common: ruled out |
| Gal's accurate tables | the published error rate has the right size, but the result depends on table points that I found in no approved document: cannot be tested |

The simulation uses Taylor coefficients instead of Tang's fitted ones. That moves single cases, not two thirds of them. Its lines for
2^4, 2^11 and 2^12 entries of the exponential suffer from my split of ln 2 and too short a series and say nothing. The column "chance" in E09
assumes independent errors, which does not hold: all methods fail next to midpoints.

No published method that I could test explains the exceptions. I did not fit tables or formulas to them.

---

## What was compared with the JVM

Reference: Temurin 17.0.21.1+2, Linux x86-64. A result counts as different if one bit differs.

`log1p` and `expm1` gave the JVM's bits for all 1.1 x 10^9 random arguments each and for all structured ones.

`log10`, `pow`, `log` and `exp` return the correctly rounded value. The JVM does so in nearly all cases, not in all; every
difference found is one unit in the last place, in both directions. The module cannot recognize these cases.

| Function | Arguments | Cases | Different | Rate |
|---|---|---|---|---|
| log10 | binary exponent -60 to 0 | 3 x 10^8 | 258 | 8.6 x 10^-7 |
| log10 | 0.5 to 2 | 3 x 10^8 | 5,623 | 1.9 x 10^-5 |
| log10 | binary exponent -1074 to 20 | 5 x 10^8 | 32 | 6.4 x 10^-8 |
| pow | base 10, exponent -325 to 10 | 4 x 10^8 | 196,988 | 4.9 x 10^-4 |
| pow | base 2, exponent -1080 to 10 | 2 x 10^8 | 92,301 | 4.6 x 10^-4 |
| pow | base of binary exponent -20 to 20, exponent -30 to 30 | 10^8 | 56,493 | 5.6 x 10^-4 |
| log | binary exponent -60 to 0 | 3 x 10^8 | 171 | 5.7 x 10^-7 |
| log | 0.5 to 2 | 2 x 10^8 | 2,369 | 1.2 x 10^-5 |
| exp | -740 to 700 | 5 x 10^8 | 1,148,127 | 2.3 x 10^-3 |

`pow(10, -q / 10)` has no difference for q = 0 to 255. All special cases of the Javadoc agree. Next to the range limits
and for bases next to 1 with exponents near 10^10 the JVM's error is larger and differences are more frequent.

Not covered: a second processor model. Speed: 0.9 to 1.9 times the time of the platform's functions for the usual
arguments, 4.3 times for `pow` with a base within 2^-8 of 1 and an exponent of 10^5. `src/math/tables.rs` is generated;
its generator is in the evidence archive.

## Provenance: the author's own statement

From the author's report, without its remarks on the working environment. The full report is in the evidence archive.

### Documents

- Javadoc of java.lang.Math and java.lang.StrictMath (Java SE 17), man page `java` of the JDK; IEEE 754-2019. Used from knowledge, except the man page.
- fdlibm 5.3: https://netlib.org/fdlibm/ (readme, s_log1p.c, s_expm1.c read; e_log.c, e_log10.c, e_exp.c, e_pow.c fetched, not used).
- J. Harrison, Floating point verification in HOL Light: the exponential function, https://www.cl.cam.ac.uk/~jrh13/papers/tang.pdf
  (describes Tang's exponential; the single precision version).
- From knowledge, not opened: P. T. P. Tang, ACM TOMS 15 (1989) and 16 (1990); T. J. Dekker, Numer. Math. 18 (1971); A. Ziv, ACM TOMS 17
  (1991); S. Gal and B. Bachelis, ACM TOMS 17 (1991; error rate from a search result); CORE-MATH (idea only, no code read).
- No page with JDK code came up, so none had to be closed.

### Declarations

- I opened no file of the products and no JDK source or class file. The only code I disassembled was my own crate's.
- From training I have a general idea of where the JVM's versions of these functions come from. I did not use it, looked for no such
  source, and nothing in the crate rests on it.
