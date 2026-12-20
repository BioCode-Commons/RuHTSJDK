# Replacing JEXL in RuGATK

**Contract v0.4 · Numeric variant predicates · Draft for integration**

RuHTSJDK compiles named numeric predicates over `POS`, `QUAL`, `N_ALLELES`, `DP` and `GQ`. It evaluates each predicate against a site and an optional sample. RuGATK parses arguments, traverses records and decides whether a match selects a record or adds a filter. RuGATK also owns filter labels and output formatting.

Pin the RuHTSJDK revision that provides the API used by your caller. In particular, a caller that observes builder edits between lookups needs a revision with `JEXLMap::forSharedRecord`. Keep the current RuGATK path active until the corresponding tool passes end-to-end comparison. Reject unsupported syntax before traversal. A reached value with an unsupported type is an evaluation error. RuHTSJDK runs this profile natively and has no Java fallback.

| Reference | Pinned source |
| --- | --- |
| Expression compilation and scalar matching | [HTSJDK 5.0.0, VariantContextUtils](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/src/main/java/htsjdk/variant/variantcontext/VariantContextUtils.java#L218-L399) |
| Lazy evaluation and missing values | [JEXLMap](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/src/main/java/htsjdk/variant/variantcontext/JEXLMap.java#L168-L218) and [JexlMissingValueTreatment](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/src/main/java/htsjdk/variant/variantcontext/JexlMissingValueTreatment.java) |
| Visibility of builder edits | [VariantContextBuilder.make](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/src/main/java/htsjdk/variant/variantcontext/VariantContextBuilder.java#L641-L664) and [CommonInfo](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/src/main/java/htsjdk/variant/variantcontext/CommonInfo.java#L53-L68) |
| Caller behavior | [GATK 4.7.0.0](https://github.com/broadinstitute/gatk/tree/0cde69eed30339f5978cbb1ac6e5cf3662f9e1f8) |
| Original language | [Apache Commons JEXL 2.1.1 in the pinned HTSJDK build](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/build.gradle) |

## 1. Adapter API

Import from `ruhtsjdk::htsjdk::variant::variantcontext`. Preserve the existing CLI option names and expression text. Compile site and genotype arguments into separate lists. Share the immutable compiled lists across workers and keep each cache local to one record, sample and missing-value policy.

| Input available to the caller | Single decision | Lazy cache |
| --- | --- | --- |
| Typed projection with all necessary lookups resolved safely | `VariantContextUtils::r#match` | `JEXLMap::new` |
| Fixed `VariantContext`, including fields that can be shadowed or fail conversion | `VariantContextUtils::matchRecord` | `JEXLMap::forRecord` |
| `SharedVariantContext` with INFO or FILTER edits between decisions | Pass a fresh `&site.snapshot()` to `matchRecord` for an independent decision | `JEXLMap::forSharedRecord` |

```rust
use ruhtsjdk::htsjdk::variant::variantcontext::{
    ExpressionError, GenotypeJEXLContext, JexlMissingValueTreatment,
    JexlVCMatchExp, VariantContextUtils, VariantJEXLContext,
};

pub fn prepare(
    names: &[&str],
    predicates: &[&str],
) -> Result<Vec<JexlVCMatchExp>, ExpressionError> {
    VariantContextUtils::initializeMatchExpsFromLists(names, predicates)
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

Translate Java `map.get(rule)` to Rust `cache.getExpression(rule)`. Only a reached missing value invokes the policy. Each successful decision, including false, stays in the cache. A failed evaluation can be retried.

Rust also provides a name lookup, `cache.get(name)`, returning `Result<Option<bool>, ExpressionError>`. It uses the first matching name and returns `Ok(None)` for an unknown name. Passing a string key to [Java `JEXLMap.get(Object)`](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/src/main/java/htsjdk/variant/variantcontext/JEXLMap.java#L84-L99) raises `ClassCastException` even if the string matches a registered name.

### Choosing the compilation order

Pick the overload that matches the caller. A different rule order can change which expression fails first, which labels appear in a header and which rules a short-circuiting caller reaches.

| Caller input | Rust entry point | Order and duplicate handling |
| --- | --- | --- |
| One named rule | `JexlVCMatchExp::new(name, source)` | Compiles one rule and retains the original source. |
| Java arrays | `VariantContextUtils::initializeMatchExpsFromArrays(names, predicates)` | Resolve duplicate names before parsing. The last expression wins. Traverse the distinct names using the pinned JDK string-key hash order. |
| Java lists | `VariantContextUtils::initializeMatchExpsFromLists(names, predicates)` | Uses the same semantics as the array overload. |
| Java map | `VariantContextUtils::initializeMatchExpsFromMap(entries)` | Supply unique entries in the reference map's iteration order. The method consumes exactly the order provided. |
| Explicit first-appearance order | `VariantContextUtils::initializeMatchExps(names, predicates)` | Resolve duplicates before parsing and keep the first position of each distinct name. |

Use the list or array overload for RuGATK arguments passed to the equivalent Java overload. A Rust `HashMap` has its own iteration order. Preserve the reference order explicitly when using the map overload. The nullable forms are `initializeMatchExpsFromOptionalArrays`, `initializeMatchExpsFromOptionalLists` and `initializeMatchExpsFromOptionalMap`. They accept optional containers and optional strings for interoperability checks.

### Evaluating a native record

For a caller that owns a `VariantContext`, pass the record and optional sample directly. Use this path when a filter name or a FORMAT field can shadow a site field.

```rust
use ruhtsjdk::htsjdk::variant::variantcontext::{
    ExpressionError, Genotype, JEXLMap, JexlMissingValueTreatment,
    JexlVCMatchExp, VariantContext, VariantContextUtils,
};

pub fn evaluate(
    site: &VariantContext,
    sample: Option<&Genotype>,
    rules: &[JexlVCMatchExp],
    policy: JexlMissingValueTreatment,
) -> Result<Vec<bool>, ExpressionError> {
    let mut cache = JEXLMap::forRecord(rules, site, sample, policy);
    rules.iter().map(|rule| cache.getExpression(rule)).collect()
}

pub fn evaluate_one(
    site: &VariantContext,
    sample: Option<&Genotype>,
    rule: &JexlVCMatchExp,
    policy: JexlMissingValueTreatment,
) -> Result<bool, ExpressionError> {
    VariantContextUtils::matchRecord(site, sample, rule, policy)
}
```

The sample must be the genotype chosen by the caller. The API does not select a sample by name. Resolve only the fields reached by the predicate, using the first applicable rule in each row.

| Field | Sample lookup when a genotype is supplied | Site lookup |
| --- | --- | --- |
| `GQ` | Always use the dedicated getter, including its missing sentinel of −1. | In site scope, read INFO/GQ and then consider an exact FILTER label. |
| `DP` | Use a present FORMAT/DP. Otherwise check the sample FT string and then the site. An extended field named DP is ignored. | Read INFO/DP and then consider an exact FILTER label. |
| `POS`, `QUAL`, `N_ALLELES` | Check an extended genotype attribute with that name, then the sample FT string, then the site. | Use the built-in value even when an INFO field or site FILTER has the same name. |

A sample FT match is a substring test. A matching filter supplies the string `"1"` in Java and the number 1 for native numeric comparisons. Site FILTER membership is tested only when the requested INFO key is absent. A present null attribute yields a missing value immediately. It prevents the lower-priority lookup.

A reached INFO or extended attribute must be `VariantAttribute::Integer` or `VariantAttribute::String` accepted by Rust's `parse::<i32>()`. That parser accepts an optional sign and leading zeroes, with no surrounding whitespace. The literal grammar in section 3 is narrower. An array, list, floating-point attribute, malformed text or a present `VariantAttribute::Missing` produces `UnsupportedValue`. The missing-value policy applies to a null attribute or a lookup that exhausts all applicable fallbacks. A dedicated sample GQ remains numeric even when missing.

Preserve the caller's decoding stage. For example, the text VCF reader retains INFO `DP=.` as the string `"."`. A reached `DP > 0` then produces `UnsupportedValue` in Rust. With valid header metadata, `VariantContext::fullyDecode` converts that scalar dot to `VariantAttribute::Null`, so the same predicate invokes the missing policy. Either form prevents a site FILTER named `DP` from supplying 1. Do not force full decoding merely to prepare a predicate.

Use `matchSite(site, rule)` or `matchGenotype(site, sample, rule)` for the default missing policy. The collection counterparts `matchSiteExpressions` and `matchGenotypeExpressions` return lazy maps. `matchRecordExpressions(site, sample, rules, policy)` accepts an explicit policy. These methods are associated functions on `VariantContextUtils`. The scalar `matchRecord` requires a record reference.

The nullable overloads, including `JEXLMap::forRecord` and `JEXLMap::forSharedRecord`, use an empty scope when the site is `None`. A supplied sample cannot populate this scope. Every expression in the supported grammar needs at least one field, so each pending lookup on an absent site uses the missing policy.

### Observing builder edits between lookups

Java keeps a reference to the site in its evaluation context. Use `JEXLMap::forSharedRecord(rules, site, sample, policy)` when edits to shared INFO or FILTER collections must reach later lookups. The site argument accepts `&SharedVariantContext` or `Option<&SharedVariantContext>`. The sample is an `Option<&Genotype>` chosen by the caller. The cache borrows the rules, site and sample. The originating builder remains available for edits.

This example deliberately compiles two identical rules separately. Compiling duplicate names through the list overload would leave just one rule.

```rust
use ruhtsjdk::htsjdk::variant::variantcontext::{
    JEXLMap, JexlMissingValueTreatment, JexlVCMatchExp, VariantAttribute,
    VariantContext, VariantContextBuilder,
};

pub fn observe_edits(
    input: &VariantContext,
) -> Result<[bool; 4], Box<dyn std::error::Error>> {
    let rules = [
        JexlVCMatchExp::new("depth", "DP > 5")?,
        JexlVCMatchExp::new("depth", "DP > 5")?,
    ];
    let mut builder = VariantContextBuilder::fromVariant(input);
    builder.attribute("DP", VariantAttribute::Integer(3));
    let site = builder.makeShared(true)?;
    let mut cache = JEXLMap::forSharedRecord(
        &rules, &site, None, JexlMissingValueTreatment::THROW,
    );
    let first = cache.getExpression(&rules[0])?;
    builder.attribute("DP", VariantAttribute::Integer(9));
    let cached = cache.getExpression(&rules[0])?;
    let fresh = cache.getExpression(&rules[1])?;
    let _ = cache.put(&rules[0], None);
    let recomputed = cache.getExpression(&rules[0])?;
    Ok([first, cached, fresh, recomputed])
}
```

The result is `[false, false, true, true]`. An uncached evaluation takes a fresh snapshot of the shared site and then applies `matchRecord`. A cache hit skips the snapshot. Passing one initial snapshot to `forRecord` would give four false decisions. Rebuilding the entire cache after each edit would also change the result by discarding the first decision.

The visibility of an edit depends on how the builder created the site.

- `makeShared(true)` preserves the builder's existing modification flags. A nonempty, modifiable INFO map and a modifiable FILTER set can remain shared. If INFO was empty at creation, a later addition to the builder's map is invisible to that site. Replacing a collection leaves earlier sites attached to the old collection.
- `makeShared(false)` makes the next ordinary `attribute`, `rmAttribute` or `filter` edit copy the affected collection first. In the example above this gives four false decisions. A direct bulk `putAttributes` can still update a linked nonempty map, as in [Java's bulk setter](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/src/main/java/htsjdk/variant/variantcontext/VariantContextBuilder.java#L289-L298).
- Rust `make()` and `makeWithOptions(true)` both return an owned `VariantContext` with fixed INFO and FILTER collections. The boolean flag alone cannot provide the shared view.

Use the builder for interleaved edits. Rust prevents methods requiring `&mut SharedVariantContext` on the same site while the cache still borrows it. A caller that replaces the site's own collections in place needs separate adaptation. The live constructor snapshots the site for each pending expression, so prefer `forRecord` for a stable input.

### Cache identity and evaluation order

A cache key identifies a compiled expression object. Keep the rules at stable addresses for the map's lifetime. Passing an unregistered expression to `getExpression` adds it only after a successful evaluation. `getExpression(None)` gives `NullKey`. `put(rule, None)` registers the rule if necessary and clears its decision. `put(rule, Some(value))` stores a decision directly. Both forms return the previous decision, if any.

Under `THROW`, a missing field leaves a registered key pending and an unregistered key absent. With a shared site, supplying the field before a retry can make the same lookup succeed. Under either boolean policy, the first missing lookup succeeds with the policy's boolean and remains cached after the edit. Reset that key to request a fresh decision.

Java returns [live views of the backing map](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/src/main/java/htsjdk/variant/variantcontext/JEXLMap.java#L112-L135). A later `put` changes the contents seen through an existing values view. Removing a key through the key set changes the map, even though a direct `map.remove` throws. Rust `keySet()` returns a read-only iterator and `values()` returns a `Vec<bool>` snapshot. Fetch a new snapshot after updates. Callers that mutate Java collection views need a separate adaptation.

Compilation order and cache traversal are separate. The Java cache uses identity-based expression keys in a `HashMap`. Its enumeration can vary between JVM runs. The native `keySet()` and `values()` preserve registration order. Calling `values()` evaluates pending entries immediately and preserves completed decisions if a later evaluation fails. Different traversal orders can change the first failure and which decisions remain cached. Iterate the original compiled slice and call `getExpression` for each rule when the caller controls order. The `evaluate` example above requests every decision. In a caller that exits on the first match, call `getExpression` inside that loop so later expressions remain unevaluated.

## 2. Project the record without changing its meaning

The caller supplies typed values from the exact record being filtered. Compact projections cannot retain an incompatible operand for later evaluation. If an operand could fail conversion or be shadowed, use `matchRecord` so a skipped branch cannot cause a premature error. Never encode an invalid value as absent.

| Field | Rust representation | Site scope | Sample scope |
| --- | --- | --- | --- |
| `POS` | `pos: i32` | One-based start | Same site |
| `QUAL` | `qual: f64` | Preserve the original operation `-10.0 * getLog10PError()`, including the missing sentinel of −10 | Same site |
| `N_ALLELES` | `n_alleles: i32` | Count including the reference allele | Same site |
| `DP` | `dp: Option<i32>` | Integer INFO/DP or absent | FORMAT/DP when present, otherwise INFO/DP |
| `GQ` | `gq: Option<i32>` | Integer INFO/GQ or absent | Dedicated sample GQ, or −1 when absent |

All five fields belong to `VariantJEXLContext`. Only `dp` and `gq` belong to `GenotypeJEXLContext`. Pass `None` for site scope. A present sample with two absent fields still requires `Some(&sample)`. Normalize a missing FORMAT/DP sentinel to `None` before lookup. Preserve zero as `Some(0)`. Route records with a field collision to native record evaluation.

Check the original genotype filter string before falling back to site fields. The upstream FT check uses substring matching. For example, `LowDP` can shadow INFO/DP when FORMAT/DP is absent. Use the record API for this case.

See the pinned [site lookup](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/src/main/java/htsjdk/variant/variantcontext/VariantJEXLContext.java) and [sample lookup](https://github.com/samtools/htsjdk/blob/fb578787cd8aa2f5b3900b0f3150993d5841e013/src/main/java/htsjdk/variant/variantcontext/GenotypeJEXLContext.java).

## 3. Accepted expressions and errors

| Production | Accepted syntax |
| --- | --- |
| Expression | One or more conjunctions separated by `\|\|` |
| Conjunction | One or more terms separated by `&&` |
| Term | A comparison, `(expression)` or `!(expression)` |
| Comparison | One supported field, then `==`, `!=`, `<`, `<=`, `>` or `>=`, then a signed decimal i32 literal |

Field names are case sensitive. Use ASCII whitespace between tokens. A literal may have a minus immediately before the digits. A leading plus, space after the minus or redundant leading zero is unsupported. Parentheses may nest up to 64 levels. Finite QUAL values retain their f64 representation. Comparisons have no tolerance. Unsupported syntax includes decimal fractions as literals, arithmetic, strings, arrays, arbitrary INFO keys, regular expressions and method calls such as `vc.getGenotype(...)`. Never replace an unsupported condition with a constant, strip it out or pass it to a host scripting engine.

Evaluate from left to right with short-circuiting. A missing value in a skipped branch has no effect. A reached missing value ends evaluation of the entire rule. Apply the policy once, then let the caller apply inversion. In site scope with positive POS, no INFO/DP and no FILTER named `DP`, `POS > 0 || DP > 10` succeeds under every policy. Reversing the operands makes the result policy-dependent. Adding a site FILTER named `DP` makes the reversed rule succeed under every policy because the comparison now sees 1 and falls through to POS.

| Condition | Outcome | Caller action |
| --- | --- | --- |
| Different list lengths | `LengthMismatch { names, expressions }` | Fail argument validation and retain both argument lists for the upstream diagnostic |
| Unknown field, malformed expression or unsupported syntax | `UnsupportedExpression { name, offset }` | Show the original argument and zero-based UTF-8 byte offset at the parser stop |
| Missing under `TREAT_AS_MISMATCH` (default) | `Ok(false)` | Apply the caller's inversion |
| Missing under `TREAT_AS_MATCH` | `Ok(true)` | Apply the caller's inversion |
| Missing under `THROW` | `MissingValue` | Preserve the upstream exception message and abort |
| Reached non-finite site QUAL | `NonFiniteQual` | Report unsupported input |
| Reached incompatible recorded attribute | `UnsupportedValue { field }` | Preserve the rule and rejected input for diagnostics. Propagate the evaluation error regardless of the missing policy. |
| Null constructor argument or invalid nullable input | `InvalidArgument(message)` or `NullPointer(message)` | Preserve the diagnostic for the selected overload. |
| Null key passed to `getExpression` | `NullKey` | Reject the lookup. |
| `containsValue`, `remove`, `entrySet` or `clear` | `UnsupportedMapOperation(operation)` | Report an unsupported operation. |

Under `THROW`, the Java `IllegalArgumentException` message and the native `MissingValue` display text are both `Jexl Expression couldn't be evaluated because there was a missing value.`

A Java diagnostic may require more context than the native error retains. For instance, a reached `DP > 0` with nonnumeric text in INFO/DP can raise Java `NumberFormatException`. The same predicate with an integer array can raise `IllegalArgumentException` naming the rule. Both native outcomes are `UnsupportedValue { field: "DP" }`. The error alone cannot recover the rejected value or reference exception class. Report any caller-side translation separately from direct exception equality. Do not infer a diagnostic for another operand type or predicate.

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

#### Header descriptions and sample fields

Keep the original expression text beside the compiled predicate. GATK 4.7.0.0 [builds both filter descriptions](https://github.com/broadinstitute/gatk/blob/0cde69eed30339f5978cbb1ac6e5cf3662f9e1f8/src/main/java/org/broadinstitute/hellbender/tools/walkers/filters/VariantFiltration.java#L253-L284) using the site inversion flag. Apply the following rules when rendering the VCF.

| Option | Site decision in `FILTER` | Sample decision in `FT` | Descriptions in both `##FILTER` lines |
| --- | --- | --- | --- |
| Neither | Original | Original | Original expressions |
| `--invert-genotype-filter-expression` | Original | Inverted | Original expressions |
| `--invert-filter-expression` | Inverted | Original | Prefix each expression with `Inverse of: ` |
| Both | Inverted | Inverted | Prefix each expression with `Inverse of: ` |

The prefix includes one trailing space. Keep each filter ID unchanged. Never feed the displayed description back into the expression compiler.

For an input without existing sample filters, declare `FT` in the header when genotype filters are configured. Omit `FT` from a record's `FORMAT` when no genotype is filtered. If any genotype is filtered, write the applicable filter names for that sample and `PASS` for passing called samples. Keep the genotype and its original attributes unless another option changes them.

### Additional callers

| Caller | Required adaptation | Integration status |
| --- | --- | --- |
| [VariantEval](https://github.com/broadinstitute/gatk/blob/0cde69eed30339f5978cbb1ac6e5cf3662f9e1f8/src/main/java/org/broadinstitute/hellbender/tools/walkers/varianteval/stratifications/JexlExpression.java) | Keep the baseline `none` state, then all matching names in Java string order. Preserve inherited compilation in AlleleFrequencyQC. | Numeric decisions available. Caller integration pending. |
| [JexlExpressionReadTagValueFilter](https://github.com/broadinstitute/gatk/blob/0cde69eed30339f5978cbb1ac6e5cf3662f9e1f8/src/main/java/org/broadinstitute/hellbender/engine/filters/JexlExpressionReadTagValueFilter.java) | Separate read-tag adapter with string attributes, lazy compilation on first read, AND and early exit. An empty list passes. Preserve the direct engine's error behavior. | Outside the variant API. Do not coerce read tags into site fields. |

## 5. Migrating a caller

Pin the RuHTSJDK source revision and the contract revision together. Enable the adapter for one caller and one supported expression profile at a time. Keep the existing path for unported tools. A capability check must reject unsupported syntax before creating output. If evaluating a record fails during traversal, propagate the failure through the caller's error handler. Preserve the [GATK writer lifecycle](https://github.com/broadinstitute/gatk/blob/0cde69eed30339f5978cbb1ac6e5cf3662f9e1f8/src/main/java/org/broadinstitute/hellbender/engine/GATKTool.java). Run the caller's close path for an open writer and preserve the resulting files, including any header, completed records and index sidecars. Do not unconditionally delete a partially written VCF or publish it as a successful result. Keep exception mapping and exit status specific to the tool.
