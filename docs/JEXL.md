# Replacing JEXL in RuGATK

**Contract v0.1 · Numeric variant predicates · Draft for integration**

RuGATK owns command-line parsing, traversal, record selection, filter labels and output formatting. RuHTSJDK compiles a named predicate once and evaluates it against a typed site and an optional sample. A match is a boolean fact. The caller decides whether it selects a record or adds a filter.

This document describes the first Rust candidate. This API has not yet been published on `main`. Keep the current RuGATK path active until the corresponding tool passes end-to-end comparison. Unsupported expressions must produce an explicit diagnostic before processing records. There is no Java fallback inside RuHTSJDK.

| Reference | Pinned source |
| --- | --- |
| Expression compilation and scalar matching | [HTSJDK 5.0.0, VariantContextUtils](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/src/main/java/htsjdk/variant/variantcontext/VariantContextUtils.java#L218-L399) |
| Lazy evaluation and missing values | [JEXLMap](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/src/main/java/htsjdk/variant/variantcontext/JEXLMap.java#L168-L218) and [JexlMissingValueTreatment](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/src/main/java/htsjdk/variant/variantcontext/JexlMissingValueTreatment.java) |
| Caller behavior | [GATK 4.7.0.0](https://github.com/broadinstitute/gatk/tree/0cde69eed30339f5978cbb1ac6e5cf3662f9e1f8) |
| Original language | [Apache Commons JEXL 2.1.1 in the pinned HTSJDK build](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/build.gradle) |

## 1. Adapter API

Import from `ruhtsjdk::htsjdk::variant::variantcontext`. Preserve the existing CLI option names and expression text. Use separate compiled lists for site and genotype arguments. Share the immutable compiled lists across workers. Borrow projections for the duration of one evaluation.

```rust
use ruhtsjdk::htsjdk::variant::variantcontext::{
    ExpressionError, GenotypeJEXLContext, JexlMissingValueTreatment,
    JexlVCMatchExp, VariantContextUtils, VariantJEXLContext,
};

pub fn prepare(
    names: &[&str],
    predicates: &[&str],
) -> Result<Vec<JexlVCMatchExp>, ExpressionError> {
    VariantContextUtils::initializeMatchExps(names, predicates)
}

pub fn matches_filter(
    site: &VariantJEXLContext,
    sample: Option<&GenotypeJEXLContext>,
    rule: &JexlVCMatchExp,
    fail_missing: bool,
    invert: bool,
) -> Result<bool, ExpressionError> {
    let policy = if fail_missing {
        JexlMissingValueTreatment::TREAT_AS_MATCH
    } else {
        JexlMissingValueTreatment::TREAT_AS_MISMATCH
    };
    let matched = VariantContextUtils::r#match(site, sample, rule, policy)?;
    Ok(matched ^ invert)
}
```

The raw identifier `r#match` preserves the Java method name. Call `rule.name()` for the filter ID and `rule.source()` for the original string. Keep both. Java's rendered expression text can differ from the source. Check header text separately before enabling a writer.

For a single rule, prefer the scalar call. For repeated lookup at a fixed site and sample, use `JEXLMap::new(&rules, &site, sample, policy)`. Its `get(name)` returns `Result<Option<bool>, ExpressionError>`. An unknown rule name yields `Ok(None)`. A known rule with a missing field uses the policy below. The cache stores successful decisions, including false. `values()` evaluates all pending rules in slice order. Drop the map before moving to a different site, sample, view or policy.

**Ordering.** The original array and list overloads insert names into a Java HashMap before parsing. The last value for a repeated name wins. The candidate also resolves duplicates before parsing and retains the first position of each name. Java hash iteration can differ. Pair decisions by name and preserve any observable upstream ordering at the caller. Do not migrate order-sensitive error or header paths until the order has been reconciled. The Rust map accepts a fixed compiled set, while Java can evaluate an unregistered expression object on demand.

## 2. Project the record without changing its meaning

The caller supplies typed values from the exact record being filtered. Reject unsupported data types during projection. In particular, a malformed value, an incompatible array and a genuinely absent field have different meanings.

| Field | Rust representation | Site scope | Sample scope |
| --- | --- | --- | --- |
| `POS` | `pos: i32` | One-based start | Same site |
| `QUAL` | `qual: f64` | Preserve the original operation `-10.0 * getLog10PError()`, including the missing sentinel of −10 | Same site |
| `N_ALLELES` | `n_alleles: i32` | Count including the reference allele | Same site |
| `DP` | `dp: Option<i32>` | Integer INFO/DP or absent | FORMAT/DP when present, otherwise INFO/DP |
| `GQ` | `gq: Option<i32>` | Integer INFO/GQ or absent | Dedicated sample GQ, or −1 when absent |

All five fields belong to `VariantJEXLContext`. Only `dp` and `gq` belong to `GenotypeJEXLContext`. Pass `None` for site scope. A present sample with two absent fields still requires `Some(&sample)`. Normalize a missing FORMAT/DP sentinel to `None` before lookup. Preserve zero as `Some(0)`. Exclude records where an extended attribute or filter name would collide with a projected built-in and change resolution.

Check the original genotype filter string before falling back to site fields. The upstream FT check uses substring matching. For example, `LowDP` can shadow INFO/DP when FORMAT/DP is absent. Reject projections with a collision.

See the pinned [site lookup](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/src/main/java/htsjdk/variant/variantcontext/VariantJEXLContext.java) and [sample lookup](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/src/main/java/htsjdk/variant/variantcontext/GenotypeJEXLContext.java).

## 3. Accepted expressions and errors

| Production | Accepted syntax |
| --- | --- |
| Expression | One or more conjunctions separated by `\|\|` |
| Conjunction | One or more terms separated by `&&` |
| Term | A comparison, `(expression)` or `!(expression)` |
| Comparison | One supported field, then `==`, `!=`, `<`, `<=`, `>` or `>=`, then a signed decimal i32 literal |

Field names are case sensitive. Use ASCII whitespace, optional minus and no redundant leading zeroes. Parentheses may nest up to 64 levels. Finite QUAL values retain their f64 representation. Comparisons have no tolerance. Unsupported syntax includes decimal fractions as literals, arithmetic, strings, arrays, arbitrary INFO keys, regular expressions and method calls such as `vc.getGenotype(...)`. Never replace an unsupported condition with a constant, strip it out or pass it to a host scripting engine.

Evaluate from left to right with short-circuiting. A missing value in a skipped branch has no effect. A reached missing value ends evaluation of the entire rule. Apply the policy once, then let the caller apply inversion. For example, when site DP is absent and POS is positive, `POS > 0 || DP > 10` succeeds under all policies. Reversing the operands makes the result policy-dependent.

| Condition | Outcome | Caller action |
| --- | --- | --- |
| Different list lengths | `LengthMismatch { names, expressions }` | Fail argument validation and retain both argument lists for the upstream diagnostic |
| Unknown field, malformed expression or unsupported syntax | `UnsupportedExpression { name, offset }` | Show the original argument and zero-based UTF-8 byte offset at the parser stop |
| Missing under `TREAT_AS_MISMATCH` (default) | `Ok(false)` | Apply the caller's inversion |
| Missing under `TREAT_AS_MATCH` | `Ok(true)` | Apply the caller's inversion |
| Missing under `THROW` | `MissingValue` | Preserve the upstream exception message and abort |
| Reached non-finite QUAL | `NonFiniteQual` | Report unsupported input |

The error enum is non-exhaustive. Propagate all other errors. Preserve the command's exit behavior and diagnostics at its boundary. The candidate has no global mutable JEXL engine. The Java reference can switch silent mode across calls. Expressions whose errors depend on that mode require separate compatibility work.

## 4. RuGATK integration points

### SelectVariants

[Compilation](https://github.com/broadinstitute/gatk/blob/0cde69eed30339f5978cbb1ac6e5cf3662f9e1f8/src/main/java/org/broadinstitute/hellbender/tools/walkers/variantutils/SelectVariants.java#L588-L595) and [selection](https://github.com/broadinstitute/gatk/blob/0cde69eed30339f5978cbb1ac6e5cf3662f9e1f8/src/main/java/org/broadinstitute/hellbender/tools/walkers/variantutils/SelectVariants.java#L764-L825) use the following rules.

1. Generate zero-based `select-i` and `genotype-select-i` names. Compile each list once. Empty lists together pass every record.
2. Evaluate the post-subsetting record by default. With `--apply-jexl-filters-first`, evaluate the original record before subsetting.
3. Evaluate site rules first. For each sample rule, visit the genotypes in the upstream order. Use the default missing policy.
4. Apply `--invert-select` to each individual decision before the OR. Stop on the first success, including inside the sample loop. Inverting the combined OR changes results.
5. Keep argument compilation failures separate from the caller's user-facing evaluation errors.

### VariantFiltration

Follow [initialization and splitting](https://github.com/broadinstitute/gatk/blob/0cde69eed30339f5978cbb1ac6e5cf3662f9e1f8/src/main/java/org/broadinstitute/hellbender/tools/walkers/filters/VariantFiltration.java#L348-L381) and [filter aggregation](https://github.com/broadinstitute/gatk/blob/0cde69eed30339f5978cbb1ac6e5cf3662f9e1f8/src/main/java/org/broadinstitute/hellbender/tools/walkers/filters/VariantFiltration.java#L395-L469).

- Compile both lists before traversal. Map `--missing-values-evaluate-as-failing` to `TREAT_AS_MATCH`. A match adds the filter label.
- Use separate inversion flags for site and genotype rules. Collect every matching name. Evaluate genotype filters on called genotypes as in the [caller utility](https://github.com/broadinstitute/gatk/blob/0cde69eed30339f5978cbb1ac6e5cf3662f9e1f8/src/main/java/org/broadinstitute/hellbender/utils/variant/GATKVariantContextUtils.java#L1813-L1846).
- Build the site projection from the same input view as the Java call. Exclude pending builder changes. In allele-specific mode project each trimmed, biallelic view before combining filters. The split builder creates a fresh record with absent INFO fields, missing QUAL (−10) and no genotypes. Do not copy those fields from the original record.
- RuGATK owns previous filters, PASS versus unfiltered status, genotype conversion and header rendering. Preserve these distinctions when writing the output.

### Additional callers

| Caller | Required adaptation | v0.1 status |
| --- | --- | --- |
| [VariantEval](https://github.com/broadinstitute/gatk/blob/0cde69eed30339f5978cbb1ac6e5cf3662f9e1f8/src/main/java/org/broadinstitute/hellbender/tools/walkers/varianteval/stratifications/JexlExpression.java) | Keep the baseline `none` state, then all matching names in Java string order. Preserve inherited compilation in AlleleFrequencyQC. | Numeric decisions available. Caller integration pending. |
| [JexlExpressionReadTagValueFilter](https://github.com/broadinstitute/gatk/blob/0cde69eed30339f5978cbb1ac6e5cf3662f9e1f8/src/main/java/org/broadinstitute/hellbender/engine/filters/JexlExpressionReadTagValueFilter.java) | Separate read-tag adapter with string attributes, lazy compilation on first read, AND and early exit. An empty list passes. Preserve the direct engine's error behavior. | Outside the variant API. Do not coerce read tags into site fields. |

## 5. Handoff and acceptance

Pin the RuHTSJDK source revision and the contract revision together. Enable the adapter for one caller and one supported expression profile at a time. Keep the existing path for unported tools. A capability check must reject any unsupported invocation before creating output. When a required field type is only known during traversal, propagate the error and discard incomplete output.

Compare the original tool and the candidate on identical real inputs. Check per-rule decisions, missing and error paths, record order, filter labels, complete decoded outputs, headers, index queries and exit status. Inspect wall time and peak RSS on comparable runs. A matching scalar predicate alone cannot qualify a whole command. For a dependency-related discrepancy, isolate the library and version against the same input, document the first divergent value privately and hold the affected change.
