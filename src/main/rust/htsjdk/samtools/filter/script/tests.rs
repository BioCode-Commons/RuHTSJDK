//! Scripts with the results that HTSJDK 5.0.0 and Nashorn give for them. The
//! tables show for every record whether it passes (P), fails (F) or ends the
//! script with an error (E), or that the script is refused.

use super::{
    source::{prepare, Unfit},
    syntax::USUAL_NEED,
};
use crate::htsjdk::{
    samtools::{
        filter::{JavascriptSamRecordFilter, SamRecordFilter},
        util::Iso8601Date,
        SAMFileHeader, SAMRecord,
    },
    variant::{
        variantcontext::{filter::JavascriptVariantFilter, VariantContext, VariantContextBuilder},
        vcf::{VCFCodec, VCFHeader, VCFHeaderVersion},
    },
};
use crate::throwable::throwable;
use std::{error::Error, ops::Range, sync::Arc};

const HEADER: &[&str] = &[
    "##fileformat=VCFv4.2",
    "##FORMAT=<ID=GT,Number=1,Type=String,Description=\"g\">",
    "##FORMAT=<ID=DP,Number=1,Type=Integer,Description=\"d\">",
    "#CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\tFORMAT\tA",
];
/// The records from position 100 on. The sample gets one genotype after the other.
const INFO: &[&str] = &[
    ".", "S=0", "S=0.000", "S=0.5", "S=5", "S=30", "S=100", "S=.", "S=", "S=abc", "S=0,0",
    "S=30,5", "S", "S=-1", "S=1e-5",
];
const GENOTYPES: &[&str] = &["0/1:12", "0/1:0", "0/1:.", "./.:."];

fn variants() -> (Arc<VCFHeader>, Vec<VariantContext>) {
    let mut codec = VCFCodec::new();
    let header = codec
        .parseHeaderFromLines(HEADER, VCFHeaderVersion::VCF4_2)
        .unwrap();
    let genotypes = GENOTYPES.iter().cycle();
    let decode = |(index, (info, genotype))| {
        let start = 100 + index;
        let line = format!("1\t{start}\t.\tA\tG\t50\tPASS\t{info}\tGT:DP\t{genotype}");
        codec.decode(&line).unwrap().unwrap()
    };
    let records = INFO.iter().zip(genotypes).enumerate().map(decode).collect();
    (header, records)
}

fn verdicts(script: &str, header: &VCFHeader, records: &[VariantContext]) -> String {
    let Ok(filter) = JavascriptVariantFilter::new(script, header) else {
        return "refused".to_owned();
    };
    let mut verdicts = String::new();
    for record in records {
        match filter.tryTest(record) {
            Ok(passes) => verdicts.push(if passes { 'P' } else { 'F' }),
            Err(_) => {
                verdicts.push('E');
                break;
            }
        }
    }
    verdicts
}

/// Run every script of a table with the first records.
fn check(table: &[(&str, &str)], count: usize) {
    let (header, records) = variants();
    let mut wrong = Vec::new();
    for (script, expected) in table {
        let script = script
            .replace("VALUE", "variant.getAttribute(\"S\")")
            .replace("EVEN", "variant.getStart() % 2 == 0");
        let actual = verdicts(&script, &header, &records[..count]);
        if actual != *expected {
            wrong.push(format!("{script}: {actual} instead of {expected}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn failure(script: &str) -> impl Error + 'static {
    let (header, records) = variants();
    match JavascriptVariantFilter::new(script, &header) {
        Ok(filter) => records
            .iter()
            .find_map(|record| filter.tryTest(record).err())
            .expect("an error"),
        Err(error) => error,
    }
}

fn message(script: &str) -> String {
    let error = failure(script);
    let cause = error.source().map(|cause| format!(" | {cause}"));
    error.to_string() + &cause.unwrap_or_default()
}

/// What Java's engine says of the script, without the exception around it.
fn reason(script: &str) -> String {
    let message = message(script);
    let (_, reason) = message.split_once(" | ").unwrap_or_default();
    reason.to_owned()
}

fn prepared(script: &str) -> String {
    match prepare(script, "variant", &[], USUAL_NEED) {
        Ok(prepared) => prepared.text,
        Err(Unfit::Syntax(reason) | Unfit::Unavailable(reason) | Unfit::Deep(reason)) => {
            panic!("{reason}")
        }
    }
}

#[test]
fn attributes_are_converted_as_in_nashorn() {
    check(IDIOMS, INFO.len());
}

#[test]
fn a_script_has_the_value_of_its_last_expression_statement() {
    check(RESULTS, 3);
}

#[test]
fn exceptions_and_return_values_get_through_finally() {
    check(FINALLY, 3);
}

#[test]
fn the_parser_accepts_the_language_of_nashorn() {
    check(SYNTAX, 3);
}

#[test]
fn a_calculation_inside_of_a_choice_is_read_like_its_parts() {
    check(NESTED, INFO.len());
}

#[test]
fn a_calculation_is_read_as_its_place_asks() {
    check(PLACES, INFO.len());
}

#[test]
fn a_loop_only_assigns_for_sure_what_runs_once_in_any_case() {
    check(LOOPS, INFO.len());
}

#[test]
fn only_a_jump_that_runs_leads_behind_a_statement() {
    check(DROPPED, INFO.len());
}

#[test]
fn the_value_of_a_statement_is_used_until_another_replaces_it() {
    check(REPLACED, INFO.len());
}

#[test]
fn a_script_stops_if_the_conversion_is_not_known() {
    let stops = |script: &str| {
        let script = script.replace("VALUE", "variant.getAttribute(\"S\")");
        let message = message(&script);
        let line = script.lines().count();
        let expected = format!("Line {line}: An operator needs a number");
        assert!(message.starts_with(&expected), "{script}: {message}");
    };
    // Nashorn decides by the types of the arguments.
    let known = "function f(a, b) { return (a || 100) > b } ";
    stops(&(known.to_owned() + "f('0', 30); f('0', '30')"));
    stops(&(known.to_owned() + "try { f('0', 30); f('0', '30') } catch (e) { true }"));
    // Only one of the two ways has an effect or an exception.
    stops("function f(a, b) { return (a && n++) < b } var n = 0; f('5', '8'); f('0', 8)");
    stops(
        "f('0', '8'); f('0', 8);
         function f(a, b) { try { return (a && null.x) < b } catch (e) { return false } }",
    );
    // The result is a text, but `n` was a number.
    stops("function f(a) { var n = 2; return (a || 9) << (n += '0') } f(VALUE)");
    // The variable has no value there, or not in any case.
    stops("function f(a) { var n, r = n ^ (a && 5); n = 'a'; return r } f(VALUE)");
    stops(
        "function f(a) { var c = 5; if (c) { var n = c } else { n = n }
         return (n + true) & (a || 2) } f(VALUE)",
    );
    stops(
        "f(VALUE); function f(a) { try { null.x; var n = 1 } catch (e) { }
         n = n; return n ^ (a || 5) }",
    );
    // Something reads `m` here, but not after the last assignment.
    stops(
        "f(VALUE); var n; function f(a) { for (var m, i = 0; i < 2; i++) {
         if (m) n = m; m = 5 - (a || n++) } }",
    );
    // The way to the last line doesn't surely lead through the assignment.
    for way in [
        "do { n = 4 } while (a == 'x')",
        "do { n = 4 } while (void 0)",
        "do { n = 4 } while (a && false)",
        "do { } while ((n = 4) < 0)",
        "while ((n = 4) < 0) { }",
        "for (; (n = 4) < 0;) { }",
        "for (var i = 0; i < 1; i++) { n = 4 }",
        "for (var i = 0; i < 1; n = 4) { i++ }",
        "for (var k in { b: 1 }) { n = 4 }",
        "x: { if (a == 'x') break x; n = 4 }",
        "switch (1) { case 1: n = 4 }",
        "try { n = 4 } catch (e) { }",
    ] {
        stops(&format!(
            "function f(a) {{ var n; {way}; return (a || 100) <= n }} f(VALUE)"
        ));
    }
    // The second reading comes to `m` or `a` when `m` has another value.
    for choice in ["(a || m)", "(m ? 1 : a)"] {
        stops(&format!(
            "function f(a, b) {{ var m = 0; return ({choice} && (m = 5)) < b }} f('5', '8'); f('0', 8)"
        ));
    }
    // The script doesn't surely end with a boolean value.
    stops("var n = 0; (VALUE || n++) * 1; n");
    stops("var n = 0; if (true) { (VALUE || n++) * 1 } n - 1");
    // Both ways give the same result.
    let same = known.to_owned() + "f('5', 30); f('50', '30') && EVEN";
    check(&[(&same, "PFP")], 3);
}

#[test]
fn an_operand_with_two_readings_only_runs_once() {
    for choice in [
        "a || (n++, 7)",
        "a || (n++ ? 7 : 6)",
        "n++ ? a || 7 : 6",
        "(n++, a) || 7",
    ] {
        let script = format!(
            "var n = 0; function f(a, b) {{ return ({choice}) < b }}
             f(null, '8'); f(null, 8) && n == 2"
        );
        check(&[(&script, "PPP")], 3);
    }
}

#[test]
fn the_end_of_a_line_ends_a_statement() {
    check(LINE_ENDS, 7);
}

#[test]
fn the_least_integer_has_a_remainder() {
    check(REMAINDERS, 3);
}

#[test]
fn functions_of_arrays_treat_java_objects_as_nashorn_does() {
    check(ARRAY_FUNCTIONS, 1);
}

#[test]
fn a_script_that_needs_no_change_stays_as_it_is() {
    for script in [
        "variant.isSNP() && variant.getStart() > 5",
        "var a = variant.getAttribute('S');\n(a == null ? 0 : a) < 60",
        "/* text */ (variant.getAttribute('S') + 1).charAt(1) == '1'",
    ] {
        assert_eq!(prepared(script).trim_end(), script);
    }
    let changed = prepared("variant.getContig().l\\u0065ngth()");
    assert_eq!(changed.trim_end(), "variant.getContig().__scriptLength()");
}

#[test]
fn a_changed_script_keeps_its_lines() {
    for (script, expected) in SYNTAX.iter().chain(FINALLY) {
        if *expected != "refused" {
            let script = script.replace(' ', "\n").replace("return\n", "return ");
            let Ok(changed) = prepare(&script, "variant", &[], USUAL_NEED) else {
                continue;
            };
            let count = |text: &str| text.trim_end().matches('\n').count();
            assert!(count(&changed.text) >= count(&script), "{script}");
        }
    }
    assert!(message("1;\n\nvar o = null; o.x").ends_with(" in <eval> at line number 3 or later"));
}

#[test]
fn errors_name_the_line() {
    let own = "function f(a) {\n  a = String(a);\n  RUN;\n  return a\n}\n";
    for (run, expected) in [
        (
            "throw 'x'",
            "x in <eval> at line number 3 at column number 2",
        ),
        (
            "variant.none()",
            "TypeError: variant.none is not a function in <eval> at line number 3",
        ),
        (
            "[a].none()",
            "TypeError: [a].none is not a function in <eval> at line number 3",
        ),
        (
            "none",
            "ReferenceError: \"none\" is not defined in <eval> at line number 3",
        ),
        (
            "variant['get' + 'Structural']()",
            " in <eval> at line number 3",
        ),
    ] {
        let script = own.replace("RUN", run);
        for script in [
            format!("{script}f(1)"),
            format!("f(1);\n{script}").replacen('\n', "", 1),
        ] {
            let message = message(&script);
            assert!(message.ends_with(expected), "{script}: {message}");
        }
    }
    let stop = message(
        &own.replace("RUN", "new Date('2016/08/23')")
            .replace("}\n", "}\nf(1)"),
    );
    assert!(stop.starts_with("Line 3: The format of the date"), "{stop}");
}

/// The texts and places are those of Java's engine.
#[test]
fn errors_name_a_part_of_the_script() {
    let called = [
        ("var o = {b: {}};\n o . b /* c */\n.c()", "o.b.c", 2),
        ("var o = {}; o['p']()", "o.p", 1),
        ("var o = {}; o['p q']()", "o[\"p q\"]", 1),
        ("var o = {}; o['class']()", "o.class", 1),
        ("var o = {}; o['0'](); o.x()", "o[\"0\"]", 1),
        ("var o = {}; o[0]()", "o[0]", 1),
        ("var o = {}, k = 'k'; o[k](1, 2)", "o[k]", 1),
        ("var o = {}; o[1.5]()", "o[1.5]", 1),
        ("function f() { return 1 }\nf(1, 'x')()", "f(1, \"x\")", 2),
        ("var a = 1; (a + 1)()", "a + 1", 1),
        ("[1, 2]()", "[1, 2]", 1),
        ("this()", "this", 1),
        ("0x10()", "16", 1),
        ("var o = {x: 1}; new o.x()", "o.x", 1),
        ("var o = {};\n1 + new\n o.x(1)", "o.x", 2),
    ];
    for (script, callee, line) in called {
        assert_eq!(
            reason(script),
            format!("TypeError: {callee} is not a function in <eval> at line number {line}"),
            "{script}"
        );
    }
    let thrown = [
        ("throw 'x'", "x", 1, 0),
        ("var a = 1; if (a) throw a", "1", 1, 18),
        ("\r\n\r /* \u{e9}\u{1f600} */ throw null", "null", 3, 11),
        ("throw 1; throw 2", "1", 1, 0),
        ("if (false) throw 1; throw 2", "2", 1, 20),
        ("var e = new Error('m');\n throw e", "Error: m", 2, 1),
        ("throw [1, 2]", "[object Array]", 1, 0),
        (
            "throw {toString: function() { return 'T' }}",
            "[object Object]",
            1,
            0,
        ),
        (
            "function E() { } E.prototype = new Error('p');\nthrow new E()",
            "Error: p",
            2,
            0,
        ),
        ("throw variant.getAlleles()", "[A*, G]", 1, 0),
        // The script itself stays as it is.
        (
            "function f(a) { if (a) throw a }\nthrow '' + f",
            "function f(a) { if (a) throw a }",
            2,
            0,
        ),
    ];
    for (script, text, line, column) in thrown {
        assert_eq!(
            reason(script),
            format!("{text} in <eval> at line number {line} at column number {column}"),
            "{script}"
        );
    }
    // A place that is not certain is left out, and so is a name.
    for (script, expected) in [
        (
            "if (false) none;\nnone",
            "ReferenceError: none is not defined",
        ),
        (
            "/* throw */ throw 1; throw 2",
            "1 in <eval> at line number 1",
        ),
        (
            "var a = 1; (-a)()",
            "TypeError: not a callable function in <eval> at line number 1",
        ),
        (
            "function F() { } new F(); new F.x()",
            "TypeError: not a constructor in <eval> at line number 1",
        ),
    ] {
        assert_eq!(reason(script), expected, "{script}");
    }
}

#[test]
fn errors_name_the_reason() {
    let syntax = message("true;\nlet a = 1");
    assert!(
        syntax.starts_with("Script error in input | Line 2: "),
        "{syntax}"
    );
    let (header, _) = variants();
    let error = JavascriptVariantFilter::new("let a = 1", &header).err();
    let cause = error.as_ref().and_then(|error| throwable(error.source()?));
    let class = cause.map(|cause| cause.className().to_owned());
    assert_eq!(class.as_deref(), Some("javax.script.ScriptException"));
    for script in [
        "true;\nJava.type('x')",
        "function f(a) {\nreturn (a, 1) ? 2 : 3 } f(1)",
        "function f(a) {\ndo { a++ } while (a > 5, false) } f(1)",
        "function f(a) {\ntry { return a } finally { x: { if (a) break x; a = 'b' } } } f(1)",
        "true;\nnew Object() { }",
        "function f(a) {\nswitch (a) { default: return a; case (a = 2): } } f(1)",
        "function f(a) {\nswitch (1) { default: if (a) break; return 5 } return 7 } f(1)",
        "function f(a) {\ntry { x: switch (1) { default: if (a) break; throw 5 } }\nfinally { }\nreturn 7 } f(1)",
    ] {
        let missing = message(script);
        assert!(missing.starts_with("Line 2: "), "{missing}");
        assert!(missing.contains("is not available"), "{missing}");
    }
}

/// An exception of a Java method ends the script as it is. For an error of the script itself, HTSJDK
/// makes a RuntimeException.
#[test]
fn an_exception_has_the_class_of_java() {
    fn thrown(error: &(dyn Error + 'static)) -> String {
        let outer = throwable(error).unwrap();
        let cause = outer.source().and_then(throwable);
        let again = cause.and_then(|cause| cause.source().and_then(throwable));
        // The typed error for the caller of the filter says the same once more.
        let cause = cause.filter(|cause| cause.getMessage() != outer.getMessage());
        let cause = cause.map(|cause| format!(" <- {}", cause.toString()));
        let again = again.map(|again| format!(" <- {}", again.toString()));
        outer.toString() + &cause.unwrap_or_default() + &again.unwrap_or_default()
    }
    let (header, records) = variants();
    let read = SAMRecord::new(None);
    let error =
        "javax.script.ScriptException: Error: boom in <eval> at line number 1 at column number 0";
    let error = format!("java.lang.RuntimeException: {error} <- {error}");
    for (script, expected) in [
        ("throw new Error('boom')", error.as_str()),
        (
            "NAME.getClass().none.none",
            "java.lang.RuntimeException: javax.script.ScriptException: TypeError: ",
        ),
    ] {
        let filter = JavascriptVariantFilter::new(&script.replace("NAME", "variant"), &header);
        let text = thrown(&filter.unwrap().tryTest(&records[0]).unwrap_err());
        assert!(text.starts_with(expected), "{text}");
        let header = SAMFileHeader::new();
        let script = script.replace("NAME", "record");
        let filter = JavascriptSamRecordFilter::new(&script, &header).unwrap();
        let error = SamRecordFilter::filterOut(&mut { filter }, &read).unwrap_err();
        let text = thrown(&error);
        assert!(text.starts_with(expected), "{text}");
    }
    // A script can catch an exception of Java and throw it again.
    let again = |length: usize| {
        let java = "java.lang.IndexOutOfBoundsException: Index 7 out of bounds for length";
        let place = "in <eval> at line number 2 at column number 1";
        let script = format!("javax.script.ScriptException: {java} {length} {place}");
        format!("java.lang.RuntimeException: {script} <- {script} <- {java} {length}")
    };
    let script = "try { LIST.get(7) } catch (e) {\n throw e }";
    let filter =
        JavascriptVariantFilter::new(&script.replace("LIST", "variant.getAlleles()"), &header);
    let error = filter.unwrap().tryTest(&records[0]).unwrap_err();
    assert_eq!(thrown(&error), again(2));
    let list = "record.getCigar().getCigarElements()";
    let filter =
        JavascriptSamRecordFilter::new(&script.replace("LIST", list), &SAMFileHeader::new());
    let error = SamRecordFilter::filterOut(&mut filter.unwrap(), &read).unwrap_err();
    assert_eq!(thrown(&error), again(0));
    let filter = JavascriptVariantFilter::new("function f() { return 1 + f() }\nf()", &header);
    let text = thrown(&filter.unwrap().tryTest(&records[0]).unwrap_err());
    assert_eq!(text, "java.lang.StackOverflowError");
    let filter = JavascriptVariantFilter::new("variant.getAlleles().get(99)", &header);
    let text = thrown(&filter.unwrap().tryTest(&records[0]).unwrap_err());
    let expected = "java.lang.IndexOutOfBoundsException: Index 99 out of bounds for length ";
    assert!(text.starts_with(expected) && !text.contains("<-"), "{text}");
    let filter = JavascriptVariantFilter::new("variant.getAttributeAsInt('X', 0)", &header);
    let mut record = VariantContextBuilder::fromVariant(&records[0]);
    let record = record.attribute("X", "x").make().unwrap();
    let text = thrown(&filter.unwrap().tryTest(&record).unwrap_err());
    let expected = "java.lang.NumberFormatException: For input string: \"x\"";
    assert_eq!(text, expected);
}

#[test]
fn matches_and_replace_all_take_patterns_of_java_and_the_others_of_javascript() {
    let table = [
        // matches, replaceAll and replaceFirst: java.util.regex
        (r#""a\n".replaceAll("a$", "X") == "X\n""#, "P"),
        (r#""a.bam\n".replaceFirst("\\.bam$", "") == "a\n""#, "P"),
        (r#""a\u0085c".matches("a.c")"#, "F"),
        (r#""\ud835\udcb3".matches(".")"#, "P"),
        (r#""abb".replaceAll("(?:(a)?b)+", "[$1]") == "[a]""#, "P"),
        (r#""b".matches("(a)?\\1b")"#, "F"),
        (r#""ac".matches("[a-z&&[^b]]++")"#, "P"),
        (r#""a.b".replaceAll(".", "x") == "xxx""#, "P"),
        (
            r#""a1b2".replaceAll("([a-z])(\\d)", "$2$1") == "1a2b""#,
            "P",
        ),
        (r#""a1b2".replaceFirst("\\d", "<$0>") == "a<1>b2""#, "P"),
        (r#""a$".replaceAll("\\$", "\\$x") == "a$x""#, "P"),
        // An expression of JavaScript is its text there.
        (r#""/a/g".matches(/a/g)"#, "P"),
        (r#""a:b".replaceAll(/:/g, "") == "a:b""#, "P"),
        // Java looks at the replacement when it has found something.
        (r#""a".replaceAll("b", null) == "a""#, "P"),
        (r#""a".replaceAll("a", null)"#, "E"),
        (r#""a".replaceFirst("b", null)"#, "E"),
        (r#""a".matches(null)"#, "E"),
        (r#""a".matches("a", "a")"#, "E"),
        // split, replace, match, search and RegExp: ECMAScript
        (r#""a\n".replace(/a$/, "X") == "a\n""#, "P"),
        (r#""a.b.".split(".").length == 3"#, "P"),
        (r#""a.b".replace(".", "$$") == "a$b""#, "P"),
        (r#""a1b2".replace(/([a-z])(\d)/g, "$2$1") == "1a2b""#, "P"),
        (r#"/./.test("\u0085")"#, "P"),
        (r#"/[a&&b]/.test("&")"#, "P"),
        (
            r#""ab".search("b") == 1 && "ab".match(/(a)(b)/)[2] == "b""#,
            "P",
        ),
        (
            r#"variant.getAlleles().get(0).getBaseString().split("A").length == 2"#,
            "P",
        ),
        // Only a search of JavaScript changes RegExp.$1.
        (
            r#"/(\d)/.test("a1"); "b".matches("(b)"); "b".replaceAll("(b)", "$1"); RegExp.$1 == "1""#,
            "P",
        ),
        // Half of a surrogate pair ends the script, also in a try statement.
        (r#"try { "\ud835".matches(".") } catch (e) { } true"#, "E"),
        (
            r#"try { "ab".replaceAll("b", "\ud835") } catch (e) { } true"#,
            "E",
        ),
        (
            r#"try { "\ud835\udcb3".replaceAll("", "-") } catch (e) { } true"#,
            "E",
        ),
    ];
    check(&table, 1);
    for (script, expected) in [
        (
            r#""a".matches("[a")"#,
            "java.util.regex.PatternSyntaxException: Unclosed character class near index 1\n[a\n ^",
        ),
        (
            r#""a".replaceAll("a", "$1")"#,
            "java.lang.IndexOutOfBoundsException: No group 1",
        ),
        (
            r#"true;
"\ud835".matches(".")"#,
            "Line 2: This is beyond the limits of matches, replaceAll and replaceFirst: a text has half of a surrogate pair",
        ),
    ] {
        let error = failure(script);
        let exception = throwable(&error).unwrap().toString();
        assert!(exception.contains(expected), "{script}: {exception}");
    }
}

#[test]
fn the_flag_g_moves_last_index_as_in_nashorn() {
    let table = [
        (
            r#"r.lastIndex = 1; "aab".search(r) == 1 && r.lastIndex == 2"#,
            "P",
        ),
        (
            r#""ba".search(r) == 1 && r.lastIndex == 2 && "ba".search(r) == -1"#,
            "P",
        ),
        (r#""b".search(r) == -1 && r.lastIndex == 0"#, "P"),
        (r#""aab".search(/a/) == 0 && "aab".search("b") == 2"#, "P"),
        // A replacement ends with 0, or behind an empty last match.
        (
            r#"r.lastIndex = 1; "aab".replace(r, "-") == "--b" && r.lastIndex == 0"#,
            "P",
        ),
        (
            r#"r = /a*/g; "aab".replace(r, "-") == "--b-" && r.lastIndex == 4"#,
            "P",
        ),
        (
            r#"r = /^/g; "aab".replace(r, "-") == "-aab" && r.lastIndex == 1"#,
            "P",
        ),
        (
            r#"r = /a*/; "aab".replace(r, "-") == "-b" && r.lastIndex == 0"#,
            "P",
        ),
        (
            r#"r = /^|a/g; "ba".replace(r, "-") == "-b-" && r.lastIndex == 1"#,
            "P",
        ),
        // The function sees it, and can change it until the next empty match.
        (
            r#"var s = "bab".replace(r = /a*/g, function () { return r.lastIndex });
               s == "0b11b3" && r.lastIndex == 4"#,
            "P",
        ),
        (
            r#""bab".replace(r, function () { r.lastIndex = 2 }) == "bundefinedb" && r.lastIndex == 2"#,
            "P",
        ),
        (
            r#"var s = "ab".replace(r = /b|$/g, function () { return r.lastIndex++ });
               s == "a01" && r.lastIndex == 3"#,
            "P",
        ),
        (
            r#"var s = "ba".replace(r, function () { return "ba".search(r) + "ba".replace(/$/g, "") });
               s == "b1ba" && r.lastIndex == 2"#,
            "P",
        ),
        (
            r#"try { "ba".replace(r = /a|$/g, function () { r.lastIndex = 1; throw 1 }) } catch (e) { }
               r.lastIndex == 1"#,
            "P",
        ),
        // Before the text there is nothing.
        (
            r#"r.lastIndex = -1; !r.test("a") && r.lastIndex == 0 && r.test("a")"#,
            "P",
        ),
        (
            r#"r.lastIndex = -1; r.exec("a") === null && r.lastIndex == 0"#,
            "P",
        ),
        (r#"r.lastIndex = -0.5; r.test("a")"#, "P"),
        (
            r#"r = /a/; r.lastIndex = -1; r.test("a") && r.lastIndex == -1"#,
            "P",
        ),
    ];
    let table = table.map(|(script, expected)| (format!("var r = /a/g; {script}"), expected));
    let table: Vec<_> = table
        .iter()
        .map(|(script, expected)| (&script[..], *expected))
        .collect();
    check(&table, 1);
}

#[test]
fn an_expression_keeps_last_index_for_the_next_record() {
    let table = [
        ("r.test(\"ba\")", "PFP"),
        ("\"ba\".search(r) == 1", "PFP"),
        (
            "\"ba\".replace(r, \"\") == \"b\" && r.lastIndex == 0",
            "PPP",
        ),
    ];
    let table = table.map(|(script, expected)| {
        let script = format!("if (typeof r == \"undefined\") {{ r = /a/g }} {script}");
        (script, expected)
    });
    let table: Vec<_> = table
        .iter()
        .map(|(script, expected)| (&script[..], *expected))
        .collect();
    check(&table, 3);
    check(
        &[
            ("var r = /a/g; r.test(\"ba\")", "PPP"),
            ("/a/g.test(\"ba\")", "PPP"),
        ],
        3,
    );
}

#[test]
fn a_loop_whose_content_matches_in_one_way_runs_inside_of_another() {
    let table = [
        (r#"/^(?:(\d+[MID])+,)+$/.exec("1M22I,3D,")[1] == "3D""#, "P"),
        (r#"/^(?:(\d+[MID])+,)+$/.test("1M22I,3,")"#, "F"),
        (r#"/^(?:(\d+[MID]){2},)+$/.test("10M2I,3M4D,")"#, "P"),
        (r#"/^(?:(\d+[MID]){2},)+$/.test("10M2I4D,3M,")"#, "F"),
        (
            r#""1M2I,3D4I".replace(/(?:(\d+)([MID])){2}/g, "$2$1") == "I2,I4""#,
            "P",
        ),
        (r#"/(?:(A|C|G)+1)+$/.exec("1AC1G11AC1")[0] == "AC1""#, "P"),
        (r#"/^(?:([^:,]+:){2},?)+$/.test("a:b:,cc:d:")"#, "P"),
        (
            r#"/^(?:((?:\d+;)+-){1,2},)+$/.exec("1;2;-,3;-4;-,")[1] == "4;-""#,
            "P",
        ),
        (r#"/^(?:(\s*\d+)+,)*$/.test("1 2,3,")"#, "E"),
        // As the documentation proposes.
        (r#"/^(?:(\w+:){2},)+$/.test("a:1_:,b:c:,")"#, "P"),
        (r#"/^(?:(A|C|G|T)+\d)+$/.test("ACC1T2")"#, "P"),
        (r#"/^(?:(?:\d+[MID]?)+,)+$/.test("12M3,4,")"#, "P"),
        (
            r#"var r = /(\d+[MID]?)+,/g, s = "", m; while (m = r.exec("1M23,4D5I,")) s += m[1]; s == "235I""#,
            "P",
        ),
        // These can match in several ways.
        (r#"/^(?:(\d+\w)+,)+$/.test("123,4a,")"#, "E"),
        (r#"/^(?:(\d+[^,])+,)+$/.test("123,4a,")"#, "E"),
        (r#"/^(?:(\d+M?)+,)+$/.test("12M3,")"#, "E"),
        (r#"/^(?:([a-z]+[A-Z])+,)+$/i.test("abC,")"#, "E"),
        (r#"/^(?:(a|ab)+,)+$/.test("aab,")"#, "E"),
        (r#"/^(?:(\d*[MID]*;?)+,)+$/.test("1M,")"#, "E"),
        (r#"/^(?:([\x30-\x39]+[!-a])+,)+$/.test("12,")"#, "E"),
        (r#"/^(?:([\u0100-\u0200]+[^a])+,)+$/.test("1,")"#, "E"),
        (r#"/^(?:(\d+?[MID])+,)+$/.test("1M,")"#, "E"),
    ];
    check(&table, 1);
}

#[test]
fn parentheses_inside_of_each_other_have_a_limit() {
    let nested = |depth: usize, end: &str| {
        let (start, end) = ("(?:".repeat(depth), end.repeat(depth));
        [
            format!("/(?:{start}a{end})+/.test(\"a\")"),
            format!("new RegExp(\"(?:{start}a{end})+\").test(\"a\")"),
        ]
    };
    // The second needs two parentheses for each when it is written in another way.
    let table = [nested(250, ")"), nested(100, "b?)?")];
    let table: Vec<_> = table
        .iter()
        .flatten()
        .map(|script| (&script[..], "P"))
        .collect();
    check(&table, 1);
    for (script, reason) in [
        (&nested(20_000, ")")[0], "too deeply nested"),
        (&nested(100_000, ")")[1], "too deeply nested"),
        (&nested(200, "b?)?")[1], "that the script engine mixes up"),
    ] {
        let message = message(script);
        assert!(
            message.contains(reason),
            "{}",
            message.chars().take(300).collect::<String>()
        );
    }
}

#[test]
fn an_expression_shows_its_text_as_it_was_written() {
    let table = [
        (
            r#"/a\/b/.source == "a\\/b" && String(/a\/b/g) == "/a\\/b/g""#,
            "P",
        ),
        (
            r#"new RegExp("a/b").source == "a/b" && "" + RegExp("/") == "///""#,
            "P",
        ),
        (
            r#"/[/]\\\//.source == "[/]\\\\\\/" && RegExp("").source == "(?:)""#,
            "P",
        ),
        // An expression that is made from the text of another one.
        (r#"new RegExp(/^a\/b$/.source).test("a/b")"#, "P"),
        (r#"eval(String(/^a\/b$/)).test("a/b")"#, "P"),
        (r#"eval(String(new RegExp("a/b")))"#, "E"),
        (
            r#""/a/b/".matches(/a\/b/) && "/a/b/".matches(new RegExp("a/b"))"#,
            "P",
        ),
        // A real line break, also behind a backslash and in a copy.
        (
            r#"new RegExp("a\nb").source == "a\nb" && RegExp("\\n").source == "\\n""#,
            "P",
        ),
        (
            r#"String(new RegExp(new RegExp("\n", "g"))) == "/\n/g""#,
            "P",
        ),
        (r#"new RegExp(RegExp("^a\\\nb$").source).test("a\nb")"#, "P"),
        (r#"new RegExp("\\\n\\b").test("\n\u00e9")"#, "P"),
        (
            r#""1\n\u00e9".split(new RegExp("\\\n\\b")).length == 2"#,
            "P",
        ),
        // The function that makes them.
        (
            r#"var a = /a/; RegExp(a) === a && new RegExp(a) === a"#,
            "P",
        ),
        (
            r#"/a/ instanceof RegExp && RegExp("a") instanceof RegExp && /a/.constructor === RegExp"#,
            "P",
        ),
        (
            r#"RegExp.length == 2 && RegExp.name == "RegExp" && new RegExp().test("")"#,
            "P",
        ),
        // These don't run as they are written.
        (r#"/^(?:(?:\/a)+,?)+$/.test("/a/a,/a")"#, "P"),
        (
            r#"/\/\b/.test("/\u00e9") && !/\\\/\b/.test("/\u00e9")"#,
            "P",
        ),
        (
            r#"new RegExp("\\/\\b").test("/\u00e9") && /[/]\b/.test("/\u00e9")"#,
            "P",
        ),
    ];
    check(&table, 1);
}

#[test]
fn wrapped_expression_methods_keep_their_name_and_length() {
    let table = [
        (
            r#"String(/a/g.test) === "function test() { [native code] }""#,
            "P",
        ),
        (
            r#"var r = /a/; r.test.name === "test" && r.test.length === 1 &&
               r.compile.name === "compile" && r.compile.length === 2"#,
            "P",
        ),
        (
            r#"var s = String.prototype;
               s.search.name === "search" && s.search.length === 1 &&
               s.match.name === "match" && s.match.length === 1 &&
               s.split.name === "split" && s.split.length === 2"#,
            "P",
        ),
        // Reading the last match installs a second wrapper on these methods.
        (
            r#"var m = RegExp.$1, r = /a/, s = String.prototype;
               r.exec.name === "exec" && r.exec.length === 1 &&
               s.replace.name === "replace" && s.replace.length === 2"#,
            "P",
        ),
    ];
    check(&table, 1);
}

#[test]
fn expressions_of_javascript_follow_nashorn_or_end_the_script() {
    let table = [
        // Nashorn rejects these.
        (r#"/(?=a)*a/.test("a")"#, "refused"),
        (r#"/\b+a/.test("a")"#, "refused"),
        (r#"/(?<=a)b/.test("ab")"#, "refused"),
        (r#"/(?<name>a)/.test("a")"#, "refused"),
        (r#"/a${2}b/.test("a")"#, "refused"),
        // Nashorn accepts these, the engine doesn't.
        (
            r#"try { eval("/a${2}(b)/").test("ab") } catch (e) { true }"#,
            "E",
        ),
        (
            r#"try { new RegExp("^{2}(b)").test("b") } catch (e) { true }"#,
            "E",
        ),
        (
            r#"try { eval("/a${2}b/").test("ab") } catch (e) { true }"#,
            "P",
        ),
        (
            r#"try { eval("/(a${2}(b)/").test("ab") } catch (e) { true }"#,
            "P",
        ),
        (
            r#"try { new RegExp("a${2}(?=b)").test("ab") } catch (e) { true }"#,
            "P",
        ),
        (
            r#"try { eval("/a${2}(?:b)/").test("ab") } catch (e) { true }"#,
            "E",
        ),
        (r#"/a${2}(b)/.test("ab")"#, "refused"),
        (r#"/(a{2}{2}(b))/.test("aaaab")"#, "refused"),
        (
            r#"try { new RegExp("(\\b{2}(b))").test("b") } catch (e) { true }"#,
            "E",
        ),
        (
            r#"try { eval("/(?=b){0,2}(b)/").test("b") } catch (e) { true }"#,
            "E",
        ),
        (
            r#"try { new RegExp("(\\b{2}b)").test("b") } catch (e) { true }"#,
            "E",
        ),
        (r#"/[a-\d]/.test("a")"#, "refused"),
        (r#"/[\w.-\d]/.test("a")"#, "refused"),
        (r#"new RegExp("(?<=a)b").test("ab")"#, "E"),
        // The match is another one, whoever asks. A `catch` can't hide it.
        (r#"/(a)?\1b/.test("b")"#, "E"),
        (r#"/(a\1)/.test("a")"#, "E"),
        (r#"/\1?(a)/.test("a")"#, "E"),
        (r#"/a\1?(b)/.test("b")"#, "E"),
        (r#"/(?:a??)*/.test("aa")"#, "E"),
        (r#"/(?:|a)+$/.test("aa")"#, "E"),
        (r#"/(?:a+?)*$/.test("aa")"#, "E"),
        (r#"/\01/.test("\u0001")"#, "E"),
        (r#""b".search("(a)?\\1b") == 0"#, "E"),
        (
            r#"try { new RegExp("(a)?\\1b").test("b") } catch (e) { } true"#,
            "E",
        ),
        // At the end of a text.
        (r#"/^$/m.test("a\n")"#, "E"),
        (
            r#"!/^$/m.test("a") && !/^$/.test("a\n") && /^b/m.test("a\nb")"#,
            "P",
        ),
        (r#""ab".split(/(?!^)/).length == 3"#, "E"),
        (
            r#""ab".split(/(?!b)/).length == 1 && "ab".split(/^/).length == 1"#,
            "P",
        ),
        // These have the same match.
        (r#"/(a)\1/.test("aa") && /(["']?)a\1/.test("a")"#, "P"),
        (r#"/\1(a)/.test("a") && /(?!(a))\1b/.test("b")"#, "P"),
        (
            r#"/^(?:a?b?)*$/.test("abab") && /(?:a|b*)*c/.test("abbc")"#,
            "P",
        ),
        (r#"/^(\w*\s*)*$/.test("a b")"#, "P"),
        (r#"/(?:a{1,2}?)*b/.test("ab")"#, "P"),
        (r#"/(.)\1{2}/.test("abbb") && !/(.)\1{2}/.test("abb")"#, "P"),
        (r#"/(?:(?:a+?){1})+$/.test("aa")"#, "E"),
        // Here Nashorn can fail if there is a group.
        (r#"/((?!x)){2}/.test("a")"#, "E"),
        (r#""b".search(/^(?:(\w+)?){1,2}b/) == 0"#, "E"),
        (r#"/^((?:a+|b+)*)+,/.test(",")"#, "E"),
        (r#"/^(\w*)+,/.test(",") && /^((?:ab)+)+$/.test("ab")"#, "P"),
        (r#"/^(?:(?:a+|b+)*){2,},/.test(",")"#, "P"),
        (r#"/^(?:\w*,?){2,3}$/.test("a,b")"#, "P"),
        (r#"/(?:a??){2}b/.test("aab")"#, "E"),
        (
            r#""a,ba,".search(/(?:(?!,)(?:[ab]{2}|\d)?){2},/) == 2"#,
            "E",
        ),
        (r#"/^(?:(?!,)(?:[ab]{2}|\d)?){1,2},/.test("ba,")"#, "P"),
        // Loops inside of each other, of which the engine alone loses count.
        (r#"/^(?:(?:a+)+){2}$/.test("aa")"#, "P"),
        (r#"/^(?:(?:.+)+){3}$/.test("aa")"#, "F"),
        (r#"/^(?:(?:b.+?)+,)+$/.test("ba,bab,")"#, "P"),
        (
            r#""1.5,2,3.75".match(/^(?:\d+(\.\d+)?,?)+$/)[1] == ".75""#,
            "P",
        ),
        (r#""a.b".replace(/(?:(?:\b\w+)+\.?)+/, "-") == "-""#, "P"),
        (r#"/^(?:(?:\u00e9\b|x+)+ ?)+$/.test("\u00e9 xx")"#, "P"),
        (
            r#"var r = /(?:(?:a+)+,?)+/g; r.test("a,a b") && r.lastIndex == 3"#,
            "P",
        ),
        (r#"/^(?:(a+)+,)+$/.test("a,a,")"#, "E"),
        (r#"/^(?:(?:a+){1,2}){2}$/.test("aa")"#, "E"),
        (r#"/^(?:(?:ab){1,2},){2}$/.test("ab,abab,")"#, "P"),
        // Here it would never end.
        (r#"/(?:(?:a*)*)*b/.test("aa")"#, "E"),
        (r#"/(?:(?:a*)+,)*b/.test("aa,")"#, "E"),
        (r#"/(?:(?:a*)?)*b/.test("aa")"#, "F"),
        (r#"/(?:(?:a*,)*)*b/.test("aa,")"#, "F"),
        (
            r#"/[\w-]/.test("-") && /[\d-]/.test("-") && /[a-c-e]/.test("-")"#,
            "P",
        ),
        (
            r#"/a{,3}/.test("a{,3}") && /[^]/.test("a") && !/[]/.test("a")"#,
            "P",
        ),
        // The groups are others. This matters if something reads them.
        (r#"/(?:(a)|b)*/.exec("ab")[0] == "ab""#, "E"),
        (r#""ab".replace(/(?:(a)|b)*/, "[$1]") == "[a]""#, "E"),
        (r#""xaby".split(/(?:(a)|b)+/).length == 3"#, "E"),
        (r#"/(?:(a)|b)*/.test("ab") && RegExp.$1 == "a""#, "E"),
        (r#""b".match(/(a*)?b/)[0] == "b""#, "E"),
        (r#""aa".match(/(a*){1,3}/)[0] == "aa""#, "E"),
        (r#""ab".match(/(?=.(b))(a)/)[0] == "a""#, "E"),
        (
            r#"var o = { toString: function () { return /(?:(a)|b)*/.exec("ab")[0] } }; /b/.test(o)"#,
            "E",
        ),
        // A last round without a text can set them.
        (r#""b".match(/(?:(?=(b)))*b/)[0] == "b""#, "E"),
        (r#""ba".match(/(?:c|(?=(.))b?)*/)[0] == "b""#, "E"),
        (r#""b".match(/(?:a|(b?)){0,2}/)[0] == "b""#, "E"),
        (r#""a".match(/(?:c|(b?))?/)[0] == """#, "E"),
        (r#"/(?:(?=(b)))*b/.test("b")"#, "P"),
        (r#""ba".match(/(?:(?=(.))b?)*?a/)[1] == "b""#, "P"),
        (r#""b".match(/(?:(b?)a?)*/)[1] == "b""#, "P"),
        (r#""b".match(/(?:(?!(a))b?)*/)[1] === undefined"#, "P"),
        (r#"/(?:(a)|b)*/.test("ab")"#, "P"),
        (r#""xab".search(/(?:(a)|b)+/) == 1"#, "P"),
        (r#""xaby".replace(/(?:(a)|b)+/, "-") == "x-y""#, "P"),
        (r#""xaby".match(/(?:(a)|b)+/g)[0] == "ab""#, "P"),
        (r#""ba".match(/(?:(a)|b)*/)[1] == "a""#, "P"),
        (r#""a-1".match(/^(\w+)(?:-(\w+))?$/)[2] == "1""#, "P"),
        (r#""a".match(/^(\w+)(?:-(\w+))?$/)[2] === undefined"#, "P"),
        (r#""a=b;c=d".match(/^(?:(\w+)=(\w+);?)*$/)[2] == "d""#, "P"),
        (r#""ab".match(/(?=.*b)(a)/)[1] == "a""#, "P"),
        // Words have letters, marks, digits and connectors beyond ASCII.
        (r#""a\u00e9".replace(/\b/g, "|") == "|a\u00e9|""#, "P"),
        (r#""a\u00e9".replace(/\B/g, "|") == "a|\u00e9""#, "P"),
        (
            r#""\u0663-\u0301".replace(/\b/g, "|") == "|\u0663|-|\u0301|""#,
            "P",
        ),
        (
            r#""a\u2160\u00b2".replace(/\b/g, "|") == "|a|\u2160\u00b2""#,
            "P",
        ),
        (
            r#"var r = /\be/g; r.test("\u00e9 e") && r.lastIndex == 3"#,
            "P",
        ),
        (r#""\u00e9-a-".split(/\b/).length == 4"#, "P"),
        (r#""a b".split(/\b/).length == 4"#, "E"),
        (r#""a b,".split(/\b/).length == 4"#, "P"),
        (r#""a b".split(/ \b/).length == 2"#, "P"),
        // Spaces and the two cases of a letter
        (r#"/\s/.test("\u180e")"#, "E"),
        (r#"/a\s/.test("a\u00a0") && !/\s/.test("\u200b")"#, "P"),
        (r#"/s/i.test("\u017f")"#, "E"),
        (r#"/[\u0100-\u0200]/i.test("s")"#, "E"),
        (r#"/s/.test("\u017f")"#, "F"),
        (r#"/(.)\1/i.test("\u00b5\u03bc")"#, "E"),
        // Forms that nothing has shown to be the same
        (r#"/^r\u{3}$/.test("ruuu")"#, "E"),
        (r#"/[\u{61}]/.test("a")"#, "E"),
        (r#"new RegExp("\\u{61}").test("a")"#, "E"),
        (r#"/\ud83d\ude00/.test("\ud83d\ude00")"#, "E"),
        (r#"/[\ud83d\ude00]/.test("\ud83d\ude00")"#, "E"),
        (r#"/a{100001}/.test("a")"#, "E"),
        (r#"/a{0,4294967297}/.test("a")"#, "E"),
        (r#"!/a{100000}/.test("a")"#, "P"),
        (r#"/\u0061\x62\cJ\n\/\-/.test("ab\n\n/-")"#, "P"),
        (r#"/[\ud800-\udfff]/.test("\ud83d")"#, "P"),
        // In a class \W has no letters with the flag i, too
        (
            r#""Ask, _me".split(/[\W_]+/i).join() == "Ask,me" && /^[^\W_]+$/i.test("SKsk")"#,
            "P",
        ),
        (
            r#"!/[\W]/i.test("s") && /[\W]/i.test("\u00e9") && /[^\W]/.test("K")"#,
            "P",
        ),
        (
            r#"/^[\W\u017f]$/.test("\u212a") && !/[^\W]/.test("\u017f")"#,
            "P",
        ),
        (r#"/[\W]/i.test("\u212a")"#, "E"),
        // A range from a class begins with U+0000
        (r#""a, -.*/b".match(/[\w-.]+/)[0] == "a, -.*""#, "P"),
        (r#""a, -.*/b".match(/[^\w-.]+/)[0] == "/""#, "P"),
        (r#"/^[\s-\n]$/.test("\u0001") && !/[\d-\n]/.test("-")"#, "P"),
        (
            r#""5-;x".replace(/[\d-:]/g, "") == ";x" && /[\d-:]/.source == "[\\d-:]""#,
            "P",
        ),
        (r#"/(?:([\w-.]+);)+/.exec("a b;c;")[1] == "c""#, "P"),
        (r#"/[a\w-z]/.test("a")"#, "E"),
        (r#"/[+\w-.]/.test("a")"#, "E"),
        (r#"/\u00b5\u00b5/i.test("\u00b5\u03bc")"#, "E"),
        (r#"/(a)\1\9*/.test("aa")"#, "E"),
        (r#"new RegExp("(a)\\1\u0660").test("aa\u0660")"#, "E"),
        (r#"new RegExp("a{1\u0660}").test("a")"#, "E"),
        (r#"/a{1b}/.test("a")"#, "E"),
        (r#"/(?!(a))(\w)\1*/.test("b")"#, "E"),
        (r#""b".match(/(?!(a))(\w)\1/)[0] == "b""#, "P"),
        (r#"/a{,2}|{b}/.test("a{,2}")"#, "P"),
        (r#"/\ud83d\u000a/.test("\ud83d\n")"#, "E"),
        (r#"/(a*)\1\B/.test("a")"#, "E"),
        (r#"/(a)\1\B/.test("aaa")"#, "P"),
        // Flags and copies
        (
            r#"var r = /a/g; r === new RegExp(r) && r === RegExp(r)"#,
            "P",
        ),
        (
            r#"try { new RegExp(/a/g, "i"); false } catch (e) { e instanceof TypeError }"#,
            "P",
        ),
        (
            r#"try { new RegExp("a", "u"); false } catch (e) { e instanceof SyntaxError }"#,
            "P",
        ),
        (
            r#"try { new RegExp("a", "gg"); false } catch (e) { e instanceof SyntaxError }"#,
            "P",
        ),
        (r#"/a/.dotAll === undefined && !("unicode" in /a/)"#, "P"),
        (r#"try { /a/.compile("b") } catch (e) { true }"#, "E"),
        (
            r#""a,b,c".split(/(,)/).length == 5 && "abc".split(/(?:)/).length == 3"#,
            "P",
        ),
        (r#""abc".split(/(?:)/); RegExp.leftContext == """#, "E"),
        (r#""a,b".split(/,/); RegExp.leftContext == "a""#, "P"),
        (
            r#"!/(.)\1/.test("\u00b5\u03bc") && /\u00b5/.test("\u00b5")"#,
            "P",
        ),
        (
            r#"/(.)\1/i.test("\u00e4\u00c4") && /(a)\1/i.test("aA")"#,
            "P",
        ),
        (r#"/\u00c4/i.test("\u00e4") && /S/i.test("s")"#, "P"),
    ];
    check(&table, 1);
    for (script, expected) in [
        (
            "true;\n/(?=a)*a/.test(\"a\")",
            r"Line 2: A regular expression has a quantifier for a condition such as \b or (?=a)",
        ),
        (
            r#"/(a)?\1b/.test("b")"#,
            r"The regular expression /(a)?\1b/, with a reference to a group that can be without a text, is not available",
        ),
    ] {
        let message = message(script);
        assert!(message.contains(expected), "{script}: {message}");
    }
}

#[test]
fn a_choice_of_jumps_out_of_nested_finally_blocks_is_refused() {
    let around = |inner: &str| {
        format!("function f(a) {{\n a: for (;;) {{ try {{ {inner} }} finally {{ a++ }} }} }} f(1); true")
    };
    for inner in [
        "try { if (a) continue; break } finally { a++ }",
        "try { if (a) return 1; break } finally { a++ }",
        "try { a++ } catch (e) { if (a) continue a; return } finally { a++ }",
        "try { return 1 } finally { if (a) break a }",
        "try { } finally { try { if (a) continue; break } finally { a++ } }",
    ] {
        let refused = message(&around(inner));
        assert!(
            refused.starts_with("Line 2: A choice of jumps"),
            "{refused}"
        );
    }
    for inner in [
        "try { if (a) return 1; return } finally { a++ }",
        "try { for (;;) { if (a) continue; break } return } finally { a++ }",
        "try { a++ } finally { if (a) continue; break }",
        "try { a++; (function () { return })() } finally { a++ } if (a) continue; break",
    ] {
        prepared(&around(inner));
    }
}

#[test]
fn the_map_of_a_genotype_has_the_order_of_java() {
    let mut codec = VCFCodec::new();
    let header = codec
        .parseHeaderFromLines(HEADER, VCFHeaderVersion::VCF4_2)
        .unwrap();
    // The number of FORMAT names decides about the size of the map.
    for (format, call, order) in [
        ("GT:q1:PS:XX:AB:DP2", "0/1:7:7:7:7:7", "q1 XX AB PS DP2 "),
        ("GT:q1:PS:XX:AB:DP2", "0/1:7:.:7:.:7", "q1 XX DP2 "),
        ("GT:DP:HQ:EC:PID", "0/1:7:7:7:7", "HQ EC PID "),
    ] {
        let line = format!("1\t100\t.\tA\tG\t50\tPASS\t.\t{format}\t{call}");
        let record = codec.decode(&line).unwrap().unwrap();
        let script = format!(
            "var m = variant.getGenotype(0).getExtendedAttributes(), t = '';
             for each (var k in m.keySet()) t += k + ' '; t == '{order}'"
        );
        assert_eq!(
            verdicts(&script, &header, &[record]),
            "P",
            "{format} {call}"
        );
    }
}

fn nested(depth: usize) -> String {
    format!("{}EVEN{}", "(".repeat(depth), ")".repeat(depth))
}

#[test]
fn long_chains_and_deep_nestings_run() {
    let positions = (0..1000).map(|i| format!("variant.getStart() == {}", 2 * i));
    let or = positions.collect::<Vec<_>>().join(" || ");
    let and = "variant.getStart() < 500 && ".repeat(1000) + "EVEN";
    let sum = "1 + ".repeat(1000) + "variant.getStart() == 1101";
    let choices = "if (false) 1; else ".repeat(400) + "EVEN";
    let functions = "(function () { return ".repeat(100) + "EVEN" + &" })()".repeat(100);
    let state = "if (typeof n == 'undefined') n = 0; n++; ".to_owned() + &nested(400) + " && n < 3";
    check(
        &[
            (&nested(20), "PFP"),
            (&nested(400), "PFP"),
            (&or, "PFP"),
            (&and, "PFP"),
            (&sum, "FPF"),
            (&choices, "PFP"),
            (&functions, "PFP"),
            (&state, "PFF"),
        ],
        3,
    );
}

/// The time to prepare a chain must not grow much faster than its length.
#[test]
fn a_long_chain_of_any_operator_is_prepared_soon() {
    for operator in ["-", "*", "/", "%", "|", "&", "+", "<", "==", "&&", "||"] {
        let part = format!(" {operator} n {operator} (n % 7 || 5)");
        let script = format!("var n = 3; 1{}; EVEN", part.repeat(3000));
        check(&[(&script, "PFP")], 3);
    }
}

#[test]
fn operands_with_two_readings_count_for_the_nesting() {
    let choice = |depth: usize| "(p||".repeat(depth) + "1" + &")<p".repeat(depth);
    let script = |depth| {
        format!(
            "function f(p) {{ return {} }} f(5); f('5'); EVEN",
            choice(depth)
        )
    };
    check(&[(&script(3), "PFP"), (&script(60), "PFP")], 3);
}

#[test]
fn a_nesting_beyond_the_limit_is_refused() {
    let refused = message(&("true;\n".to_owned() + &nested(5000)));
    assert!(
        refused.starts_with("Line 2: Such a deep nesting"),
        "{refused}"
    );
    let evaluated = format!("eval(\"{}\")", nested(100).replace("EVEN", "true"));
    assert!(message(&evaluated).contains("Such a deep nesting"));
}

#[test]
fn a_deep_script_changes_the_read() {
    let header = Arc::new(SAMFileHeader::new());
    let mut read = SAMRecord::new(Arc::clone(&header));
    read.setReadName(Some("read"));
    for condition in ["true".to_owned(), nested(400).replace("EVEN", "true")] {
        let script = format!(
            "if ({condition}) record.setMappingQuality(record.getMappingQuality() + 1);
             record.setReadName(record.getReadName() + 'x'); if (record.getMappingQuality() == 3)
             record.getReadName().missing(); record.getMappingQuality() == 1"
        );
        let filter = JavascriptSamRecordFilter::withSharedHeader(&script, &header).unwrap();
        read.setMappingQuality(0);
        read.setReadName(Some("read"));
        assert!(!filter.tryFilterOutMut(&mut read).unwrap());
        assert!(filter.tryFilterOutMut(&mut read).unwrap());
        // The changes before an error stay.
        assert!(filter.tryFilterOutMut(&mut read).is_err());
        assert_eq!(read.getMappingQuality(), 3);
        assert_eq!(read.getReadName(), Some("readxxx"));
    }
}

/// The time zone of a process is that of all its tests. This one is UTC except
/// for the summer of 2031, in which it has the offset of London.
#[test]
fn local_time_follows_a_change_of_the_clocks() {
    const SUMMER: Range<i64> = 1_932_598_800_000..1_950_742_800_000;
    Iso8601Date::setDefaultTimezone(Some(|millis| i32::from(SUMMER.contains(&millis)) * 3600));
    let (header, records) = variants();
    for (date, value) in DATES {
        let script = format!("{date} === {value}");
        assert_eq!(verdicts(&script, &header, &records[..1]), "P", "{date}");
    }
    for (time, text) in [
        (1_932_598_800_000_i64, "Sun Mar 30 2031 02:00:00 GMT+0100"),
        (1_950_744_600_000, "Sun Oct 26 2031 01:30:00 GMT+0000"),
    ] {
        let script = format!("String(new Date({time})).substring(0, 33) == '{text}'");
        assert_eq!(verdicts(&script, &header, &records[..1]), "P", "{text}");
    }
    let name = "var name = String(new Date(1932598800000)).substring(33); name ==";
    let without = format!("{name} ''");
    assert_eq!(verdicts(&without, &header, &records[..1]), "P");
    Iso8601Date::setDefaultTimezoneName(Some(|daylight| if daylight { "BST" } else { "GMT" }));
    let with = format!("{name} ' (BST)' && String(new Date(0)).slice(-6) == ' (GMT)'");
    assert_eq!(verdicts(&with, &header, &records[..1]), "P");
    Iso8601Date::setDefaultTimezoneName(None);
    Iso8601Date::setDefaultTimezone(None);
}

#[test]
fn unusual_years_are_written_as_by_nashorn() {
    let (header, records) = variants();
    for (year, date, iso) in [
        (-271820, "Sun Mar 05 000-271820", "000-271820-03-05"),
        (-99, "Tue Mar 05 000-99", "000-99-03-05"),
        (-1, "Fri Mar 05 000-1", "000-1-03-05"),
        (0, "Sun Mar 05 0000", "0000-03-05"),
        (99, "Thu Mar 05 0099", "0099-03-05"),
        (9999, "Fri Mar 05 9999", "9999-03-05"),
        (10000, "Sun Mar 05 10000", "10000-03-05"),
    ] {
        let script = format!(
            "var d = new Date(0); d.setUTCFullYear({year}, 2, 5); d.toDateString() == '{date}'
             && String(d).indexOf('{date} 0') == 0 && d.toISOString() == '{iso}T00:00:00.000Z'
             && d.toLocaleDateString() == '{iso}'
             && d.toUTCString() == '{date}'.replace(/(...) (...) (..)/, '$1, $3 $2') + ' 00:00:00 GMT'"
        );
        assert_eq!(verdicts(&script, &header, &records[..1]), "P", "{year}");
    }
}

/// Local times of London.
const DATES: &[(&str, i64)] = &[
    ("new Date(2031, 2, 30, 0, 59).getTime()", 1_932_598_740_000),
    ("new Date(2031, 2, 30, 1, 30).getTime()", 1_932_597_000_000),
    ("new Date(2031, 2, 30, 2).getTime()", 1_932_598_800_000),
    ("new Date(2031, 9, 26, 0, 59).getTime()", 1_950_739_140_000),
    ("new Date(2031, 9, 26, 1, 30).getTime()", 1_950_744_600_000),
    ("new Date(2031, 9, 26, 2).getTime()", 1_950_746_400_000),
    ("new Date(1932600600000).setHours(1)", 1_932_597_000_000),
    ("new Date(1932600600000).setMinutes(90)", 1_932_604_200_000),
    ("new Date(1950745800000).setMinutes(5)", 1_950_743_100_000),
    ("new Date(1932600600000).setMonth(9, 26)", 1_950_748_200_000),
    ("new Date(1950747000000).getHours()", 2),
    ("new Date(1950747000000).getTimezoneOffset()", 0),
    ("new Date(1950744600000).getTimezoneOffset()", 0),
];

const NESTED: &[(&str, &str)] = &[
    ("((60 - (VALUE || 0)) || 1) & 9", "FFFFPFFPPPPPFFF"),
    (
        "function f(v) { var n = 0; n |= (60 - (v || 0)) || 1; return n } f(VALUE) > 7",
        "PPPPPPFFFFFFPPP",
    ),
    (
        "function f(a, b) { return (b || 0) & (VALUE || a) } f(3, 30) > 0",
        "PPPPPPPPPPPPFPP",
    ),
    (
        "(((VALUE ? 7 - (VALUE || 1) : 8) || 3) & 2) > 0",
        "FPPPPFPPPPPPPFP",
    ),
    ("((-(VALUE || 7) || 1) & 2) > 0", "FFFFPPFFFFFFPFF"),
    ("+(7 - (VALUE || 2)) && EVEN", "PFPFPFPFPFPFPFP"),
    // Nashorn calculates the second operand in advance.
    ("((VALUE || 8) | (5 >> 9)) == 8", "PFFFFFFFFFFFFFF"),
    ("((VALUE || 8) | (0.5 | 0)) == 8", "PFFFFFFFFFFFFFF"),
    ("((VALUE || 8) | (0.5 - 0.5)) == 8", "PPPPFFFPPPPPFFP"),
    ("((VALUE || 8) | (1e3 < 10)) == 8", "PPPPFFFPPPPPFFP"),
    ("((VALUE || 8) | (\"a\" + 1)) == 8", "PPPPFFFPPPPPFFP"),
    ("((VALUE || 8) ^ (1 + \"a\")) == 8", "PPPPFFFPPPPPFFP"),
    // But not this first one, because of `true` on the right side.
    (
        "(\"1\" + (1 + true)) - (VALUE || 5) == 7",
        "PFFFPFFFFFFFFFF",
    ),
    (
        "(\"1\" + (true + 1)) - (VALUE || 5) == 7",
        "PPPFPFFPPPPPFFF",
    ),
    (
        "function f(a) { a = u; u = u; var u; return a++ } typeof f(0) == \"number\" && EVEN",
        "PFPFPFPFPFPFPFP",
    ),
];

/// Where the result of a calculation goes decides how its parts are read.
const PLACES: &[(&str, &str)] = &[
    ("function f(a) { var n = 5; return n - (a || 9) == \"5\" } f(VALUE)", "FPPFFFFFFFFFFFF"),
    ("function f(a) { var n = 5; return n - (a || 9) == (\"-4\" + \"\") } f(VALUE)", "PFFFFFFFFFFFFFF"),
    ("function f(a) { var n = 5; return n - (a || 9) == -4 } f(VALUE)", "PPPFFFFPPPPPFFF"),
    ("function f(a) { var n = 5; return \"5\" == n - (a || 9) } f(VALUE)", "FPPFFFFFFFFFFFF"),
    ("function f(a) { var n = 5; return -4 == n - (a || 9) } f(VALUE)", "PPPFFFFPPPPPFFF"),
    ("function f(a) { var n = 5; return n - (a || 9) != \"5\" } f(VALUE)", "PFFPPPPPPPPPPPP"),
    ("function f(a) { switch (5 - (a || 9)) { case 5: return EVEN; case -4: return true } return false } f(VALUE)", "PFPFFFFFFFFFFFF"),
    ("function f(a) { switch (5 - (a || 9)) { case 5: return EVEN; case -4: return true; case \"\": } return false } f(VALUE)", "PPPFFFFPPPPPFFF"),
    ("function f(a) { switch (5 - (a || 9)) { case 5.0: return true } return false } f(VALUE)", "FFFFFFFFFFFFFFF"),
    ("function f(a) { switch (5 - (a || 9)) { case 5: return true; case 5: } return false } f(VALUE)", "FFFFFFFFFFFFFFF"),
    ("function f(a) { switch (5 - (a || 9)) { case 4 + 1: return true } return false } f(VALUE)", "FPPFFFFFFFFFFFF"),
    ("function f(a) { var n; try { return 5 - (a || 9) } finally { n = 1 } } f(VALUE) == 5", "FFFFFFFFFFFFFFF"),
    ("function f(a) { var n; try { return 5 - (a || 9) } finally { ; } } f(VALUE) == 5", "FPPFFFFFFFFFFFF"),
    ("function f(a) { try { throw a } catch (e) { return 5 - (e || 9) } finally { { } } } f(VALUE) == 5", "FFFFFFFFFFFFFFF"),
    ("function f(a) { try { try { a.b } finally { return 5 - (a || 9) } } finally { a = 1 } } f(VALUE) == 5", "FFFFFFFFFFFFFFF"),
    ("function f(a) { try { return (function () { return 5 - (a || 9) })() } finally { a = 1 } } f(VALUE) == 5", "FPPFFFFFFFFFFFF"),
    ("var o = { 5: 1 }, a = VALUE; delete o[5 - (a || 9)]; 5 in o", "PPPPPPPPPPPPPPP"),
    ("var o = { 5: 1 }, a = VALUE; o[5 - (a || 9)] = 2; o[5] == 2", "FPPFFFFFFFFFFFF"),
    ("((\"0\" || \"3\") | (VALUE || 5)) == 5", "FFFFFFFFFFFFFFF"),
    ("((\"0\" || \"3\") - (VALUE || 5)) == 0", "FFFFFFFFFFFFFFF"),
    ("function f(a) { return true ? 5 - (a || 9) : a } f(VALUE) == 5", "FPPFFFFFFFFFFFF"),
    // Nashorn drops what can't run, with all uses of `n`.
    ("function f(a) { var n = 5, m = n - (a || 9); for (;;) { if (a) return m == 5; else return false } (function () { n })() } f(VALUE)", "FFFFFFFFFFFFFFF"),
    ("function f(a) { var n = 5, m = n - (a || 9); for (;;) { if (a) break; else break } (function () { n })(); return m == 5 } f(VALUE)", "FPPFFFFFFFFFFFF"),
    ("function f(a) { var n = 5, m = n - (a || 9); for (;;) { { break } (function () { n })() } return m == 5 } f(VALUE)", "FPPFFFFFFFFFFFF"),
    ("function f(a) { var n = 5, m = n - (a || 9); for (;;) { break; (function () { n })() } return m == 5 } f(VALUE)", "FFFFFFFFFFFFFFF"),
    ("function f(a) { var n = 5, m = n - (a || 9); switch (a) { case 1: return m == 5; default: return m == 5 } (function () { n })() } f(VALUE)", "FFFFFFFFFFFFFFF"),
    ("function f(a) { var n = 5, m = n - (a || 9); return m == (true ? 5 : function () { return n }) } f(VALUE)", "FFFFFFFFFFFFFFF"),
    // Nothing uses the result of the subtraction.
    ("var n = 0; function f(a) { var m = 5 - (a || n++) } f(VALUE); n == 0", "FPPPPPPPPPPPPPP"),
    ("var n = 0; function f(a) { var m = 5 - (a || n++); return m } f(VALUE); n == 0", "FFFPPPPFFFFFPPP"),
    ("var n = 0; function f(a) { var m; if (a) { m = 5 - (a || n++) } return m } f(VALUE); n == 0", "PFFPPPPFFFFFPPP"),
    ("var n = 0; function f(a) { 5 - (a || n++) } f(VALUE); n == 0", "FPPPPPPPPPPPPPP"),
    ("var n = 0; function f(a) { a ? 5 - (a || n++) : 0 } f(VALUE); n == 0", "PPPPPPPPPPPPPPP"),
    ("var n = 0; function f(a) { return void (5 - (a || n++)) } f(VALUE); n == 0", "FPPPPPPPPPPPPPP"),
    // The name of a function is a variable as well.
    ("var n = 0; function f(a) { function g() { } return (a || n++) & g } f(VALUE); n == 0", "FFFFPPPFFFFFPPF"),
    ("var n = 0; function f(a) { function g() { return g } return (a || n++) & g } f(VALUE); n == 0", "FPPPPPPPPPPPPPP"),
    ("var n = 0; function f(a) { try { return 5 - (a || n++) } finally { return 1 } } f(VALUE); n == 0", "FPPPPPPPPPPPPPP"),
    ("var n = 0; function f(a) { try { return 5 - (a || n++) } finally { a = 1 } } f(VALUE); n == 0", "FFFPPPPFFFFFPPP"),
    ("var n = 0; function f(a) { x: { try { return 5 - (a || n++) } finally { for (;;) { break x } } } } f(VALUE); n == 0", "FPPPPPPPPPPPPPP"),
];

/// What a loop surely assigns, and what counts in one that never runs.
const LOOPS: &[(&str, &str)] = &[
    ("function f(a) { var n; do { n = 4 } while (false); return (a || 100) <= n } f(VALUE)", "FFFPFFFFFFFFPPP"),
    ("function f(a) { var n; do { n = 4 } while (1 > 2); return (a || 100) <= n } f(VALUE)", "FFFPFFFFFFFFPPP"),
    ("function f(a) { var n = 1; do { n = 4 } while (a == 'x'); return (a || 100) <= n } f(VALUE)", "FFFPFFFFFFFFPPP"),
    ("function f(a) { var n; for (n = 4; a == 'x';) { } return (a || 100) <= n } f(VALUE)", "FFFPFFFFFFFFPPP"),
    ("function f(a) { var n = 1; while (false) { n = '' } return (a || 100) <= n + 3 } f(VALUE)", "FFFPFFFFFFFFPPP"),
    ("function f(a) { n = 4; with ({}) { var n } return (a || 100) <= n } f(VALUE)", "FPPPFFFFFFFFPPP"),
    ("var n = 0; function f(a) { var m = 5 - (a || n++); while (false) { print(m) } } f(VALUE); n == 0", "FPPPPPPPPPPPPPP"),
    ("var n = 0; function f(a) { var m = 5 - (a || n++); for (; false; print(m)) { } } f(VALUE); n == 0", "FPPPPPPPPPPPPPP"),
    ("var n = 0; function f(a) { var m = 5 - (a || n++); while (false) { (function () { m })() } } f(VALUE); n == 0", "FPPPPPPPPPPPPPP"),
];

/// Statements that nothing leads to. Those that Nashorn drops don't read a variable.
const DROPPED: &[(&str, &str)] = &[
    (
        "var n = 0; function f(a) { var w = 5 - (a || n++); L: { return 0; if (a) break L } return w } f(VALUE); n == 0",
        "FPPPPPPPPPPPPPP",
    ),
    (
        "var n = 0; function f(a) { var w = 5 - (a || n++); L: { while (false) { break L } return 0 } return w } f(VALUE); n == 0",
        "FPPPPPPPPPPPPPP",
    ),
    (
        "var n = 0; function f(a) { var w = 5 - (a || n++); do { M: { break M } return 0 } while (a); return w } f(VALUE); n == 0",
        "FPPPPPPPPPPPPPP",
    ),
    (
        "var n = 0; function f(a) { var w = 5 - (a || n++); do { switch (n) { case 0: break } return 0 } while (a); return w } f(VALUE); n == 0",
        "FPPPPPPPPPPPPPP",
    ),
    (
        "var n = 0; function f(a) { var w = 5 - (a || n++); x: { do { if (a) break x; return 0 } while (a); w } return 0 } f(VALUE); n == 0",
        "FPPPPPPPPPPPPPP",
    ),
    (
        "var n = 0; function f(a) { var w = 5 - (a || n++); x: { do { if (a) break x; return 0 } while (a) } return w } f(VALUE); n == 0",
        "FFFPPPPFFFFFPPP",
    ),
    (
        "var n = 0; function f(a) { var w = 5 - (a || n++); L: do { if (a) break L; return 0 } while (a); return w } f(VALUE); n == 0",
        "FFFPPPPFFFFFPPP",
    ),
    (
        "var n = 0; function f(a) { var w = 5 - (a || n++); do { if (a) continue; return 0 } while (a == 'x'); return w } f(VALUE); n == 0",
        "FFFPPPPFFFFFPPP",
    ),
    (
        "var n = 0; function f(a) { var w = 5 - (a || n++); do { return 0 } while (w); } f(VALUE); n == 0",
        "FPPPPPPPPPPPPPP",
    ),
    (
        "var n = 0; function f(a) { var w = 5 - (a || n++); do { if (a) continue; return 0 } while (w > 9); } f(VALUE); n == 0",
        "FFFPPPPFFFFFPPP",
    ),
    (
        "var n = 0; function f(a) { var w = 5 - (a || n++); do { try { if (a) break } finally { return 0 } } while (a); return w } f(VALUE); n == 0",
        "FPPPPPPPPPPPPPP",
    ),
    (
        "var n = 0; function f(a) { var w = 5 - (a || n++); L: for (;;) { try { if (a) break L } finally { return 0 } } return w } f(VALUE); n == 0",
        "FPPPPPPPPPPPPPP",
    ),
    (
        "var n = 0; function f(a) { var w = 5 - (a || n++); L: { try { return 0 } finally { if (a) break L } } return w } f(VALUE); n == 0",
        "FFFPPPPFFFFFPPP",
    ),
    (
        "function f(a) { var n = 5, t = true, r = a & (-1 / 0 && t); L: { if (false) break L; return r } (function () { a })() } f(5) == 1",
        "PPPPPPPPPPPPPPP",
    ),
    (
        "function f(a) { var n = 5, t = true, r = a & (-1 / 0 && t); L: { return r } (function () { a })() } f(5) == 1",
        "FFFFFFFFFFFFFFF",
    ),
    (
        "function f(a, o) { var n = 5, t = true, r = n & (o.v && t); L: { if (false) break L; return r } (function () { n })() } f(VALUE, { v: -1 / 0 }) == 1",
        "PPPPPPPPPPPPPPP",
    ),
    (
        "function f(a, o) { var n = 5, t = true, r = n & (o.v && t); L: { return r } (function () { n })() } f(VALUE, { v: -1 / 0 }) == 1",
        "FFFFFFFFFFFFFFF",
    ),
];

/// Expression statements whose value a later one replaces.
const REPLACED: &[(&str, &str)] = &[
    ("var n = 0; (VALUE || n++) * 1; n == 0", "FPPPPPPPPPPPPPP"),
    (
        "var n = 0; if (true) { (VALUE || n++) * 1 } n == 0",
        "FPPPPPPPPPPPPPP",
    ),
    (
        "var n = 0; { VALUE ? 1 : 5 - (VALUE || n++) } if (n) { false } else { true }",
        "FPPPPPPPPPPPPPP",
    ),
    (
        "var n = 0; for (var i = 0; i < 2; i++) { (VALUE || n++) * 1; n == 0 } n == 0",
        "FPPPPPPPPPPPPPP",
    ),
    (
        "var n = 0; try { (VALUE || n++) * 1 } finally { n = !n } n == true",
        "FPPPPPPPPPPPPPP",
    ),
];

const LINE_ENDS: &[(&str, &str)] = &[
    ("var n = 0\nn++\n(VALUE || 0) < 60", "PPPPPPF"),
    ("var n = 0\nn--\n[VALUE || 0][0] < 60", "PPPPPPF"),
    ("var n = 0\nif (true) n++\n(VALUE || 0) < 60", "PPPPPPF"),
    (
        "var n = 5\nvar m = n-- // text\n(VALUE || 0) < 60",
        "PPPPPPF",
    ),
];

const REMAINDERS: &[(&str, &str)] = &[
    ("var n = 1 << 31; n % -1 === 0 && EVEN", "PFP"),
    ("var n = 1 << 31; n %= -1; n == 0 && EVEN", "PFP"),
    (
        "var n = 1 << 31, m = -1; (n % (m || 1)) == 0 && EVEN",
        "PFP",
    ),
];

const ARRAY_FUNCTIONS: &[(&str, &str)] = &[
    (
        "Array.prototype.slice.call(variant.getAlleles(), 1) === undefined",
        "P",
    ),
    (
        "Array.prototype.slice.call(variant.getReference().getBases()) === undefined",
        "P",
    ),
    (
        "Array.prototype.slice.call(variant.getAttributes()) === undefined",
        "P",
    ),
    (
        "Array.prototype.slice.call(variant.getAlleles().toArray(), 1).length == 1",
        "P",
    ),
    (
        "var a = variant.getAlleles().toArray(); Array.prototype.indexOf.call(a, a[1]) == 1",
        "P",
    ),
    (
        "Array.prototype.toString.call(variant.getAlleles().toArray()) == \"A*,G\"",
        "P",
    ),
    (
        "Array.prototype.join.call(variant.getAttributes()) === ''",
        "P",
    ),
];

/// Conditions of usual filters. `VALUE` stands for the attribute `S`.
const IDIOMS: &[(&str, &str)] = &[
    ("(VALUE || 0) < 60", "PPPPPPFPPPPPPPP"),
    ("(VALUE || 0) > 10", "FFFFFPPFFFFFFFF"),
    ("(VALUE || 100) > 30", "PPPFFFPPPPPPFFF"),
    ("(VALUE || \"0\") < 60", "PPPPPPFPPPPPPPP"),
    ("60 > (VALUE || 0)", "PPPPPPFPPPPPPPP"),
    ("(VALUE || 0) == 0", "PPPFFFFFFFFFFFF"),
    ("(VALUE || 0) != 0", "FFFPPPPPPPPPPPP"),
    ("(VALUE || 0) === \"0\"", "FPFFFFFFFFFFFFF"),
    ("(VALUE || -1) >= 0", "FFFPPPPFFFFFPFP"),
    ("(VALUE || 0) * 1 < 60", "PPPPPPFPPPPPPPP"),
    ("(VALUE || 0) + 1 > 1", "FFFFPPPFFFFFPFF"),
    ("-(VALUE || 7) < -6", "PPPFFPPPPPPPFFF"),
    ("(VALUE || 7) - 1 > 5", "PPPFFPPPPPPPFFF"),
    ("((VALUE || 7) | 0) == 7", "PFFFFFFFFFFFFFF"),
    ("((VALUE || 7) | 1) == 7", "PPPPFFFPPPPPFFP"),
    ("(VALUE || 0) < (VALUE || 100)", "PFFFFFFFFFFFFFF"),
    ("(VALUE && 5) < 6", "PPPPPPPFFFFFPPP"),
    ("(VALUE && VALUE.length) > 1", "FFFPFPPFFFFFFPP"),
    ("(VALUE && VALUE.length()) > 1", "FFFPFPPFFFFFE"),
    ("(VALUE || \"\").length() > 1", "FFPPFPPFFPE"),
    ("Math.max(VALUE || 3, 1) > 2", "PFFFPPPFFFFFFFF"),
    ("parseFloat(VALUE || 0) < 60", "PPPPPPFFFFFFFPP"),
    ("parseFloat(VALUE || \"0\") > 10", "FFFFFPPFFFFFFFF"),
    ("Number(VALUE || 1) == 1", "PFFFFFFFFFFFPFF"),
    ("(VALUE || 0) < 60 && (VALUE || 0) > 1", "FFFFPPFFFFFFFFF"),
    ("(VALUE || variant.getStart()) > 50", "PPPFFFPPPPPPFFF"),
    ("VALUE != null && VALUE < 60", "FPPPPPFFFFFFPPP"),
    ("VALUE != null ? VALUE < 60 : true", "PPPPPPFFFFFFPPP"),
    ("VALUE == null || VALUE > 10", "PFFFFPPFFFFFFFF"),
    ("VALUE ? VALUE < 60 : false", "FPPPPPFFFFFFPPP"),
    ("!VALUE", "PFFFFFFFFFFFFFF"),
    ("!!VALUE", "FPPPPPPPPPPPPPP"),
    ("VALUE", "FFFFFFFFFFFFPFF"),
    ("VALUE < 60", "PPPPPPFFFFFFPPP"),
    ("VALUE > 10", "FFFFFPPFFFFFFFF"),
    ("VALUE >= 0", "PPPPPPPFFFFFPFP"),
    ("60 > VALUE", "PPPPPPFFFFFFPPP"),
    ("VALUE > \"10\"", "FFFFPPPFFPPPFFP"),
    ("VALUE == 0", "FPPFFFFFFFFFFFF"),
    ("VALUE == \"0\"", "FPFFFFFFFFFFFFF"),
    ("VALUE == 30", "FFFFFPFFFFFFFFF"),
    ("VALUE === \"30\"", "FFFFFPFFFFFFFFF"),
    ("VALUE === 30", "FFFFFFFFFFFFFFF"),
    ("VALUE == null", "PFFFFFFFFFFFFFF"),
    ("VALUE == undefined", "PFFFFFFFFFFFFFF"),
    ("VALUE === null", "PFFFFFFFFFFFFFF"),
    ("VALUE === undefined", "FFFFFFFFFFFFFFF"),
    ("VALUE == true", "FFFFFFFFFFFFPFF"),
    ("VALUE == \"\"", "FFFFFFFFFFFFFFF"),
    ("VALUE + 0 > 0", "FFFPPPPFFFFFPFP"),
    ("VALUE + 1 == \"301\"", "FFFFFPFFFFFFFFF"),
    ("VALUE * 1 > 10", "FFFFFPPFFFFFFFF"),
    ("VALUE - 0 == 0", "PPPFFFFFFFFFFFF"),
    ("+VALUE", "FFFFFFFFFFFFPFF"),
    ("+VALUE > 10", "FFFFFPPFFFFFFFF"),
    ("-VALUE < 0", "FFFPPPPFFFFFPFP"),
    ("parseFloat(VALUE) < 60", "FPPPPPFFFFFFFPP"),
    ("parseFloat(VALUE) >= 0", "FPPPPPPFFFFFFFP"),
    ("parseInt(VALUE) == 30", "FFFFFPFFFFFFFFF"),
    ("Number(VALUE) == 0", "PPPFFFFFFFFFFFF"),
    ("isNaN(VALUE)", "FFFFFFFPPPPPFFF"),
    ("isNaN(parseFloat(VALUE))", "PFFFFFFPPPPPPFF"),
    ("!isNaN(VALUE) && VALUE > 10", "FFFFFPPFFFFFFFF"),
    ("String(VALUE) == \"null\"", "PFFFFFFFFFFFFFF"),
    ("(\"\" + VALUE).indexOf(\"0\") >= 0", "FPPPFPPFFFPPFFF"),
    ("(\"\" + VALUE).indexOf(\",\") < 0", "PPPPPPPPPPFFPPP"),
    ("VALUE != null && VALUE.indexOf(\"0\") == 0", "FPPPFFFFFFPFE"),
    ("VALUE != null && VALUE.toString().split(\",\").length == 2", "FFFFFFFFFFPPFFF"),
    ("typeof VALUE == \"string\"", "FPPPPPPPPPFFFPP"),
    ("typeof VALUE == \"object\"", "PFFFFFFFFFPPFFF"),
    ("\"S\" in variant.getAttributes()", "FPPPPPPPPPPPPPP"),
    ("\"S\" in variant", "FFFFFFFFFFFFFFF"),
    ("variant.hasAttribute(\"S\")", "FPPPPPPPPPPPPPP"),
    ("variant.hasAttribute(\"S\") && VALUE > 10", "FFFFFPPFFFFFFFF"),
    ("variant.hasAttribute(\"S\") && !isNaN(VALUE)", "FPPPPPPFFFFFPPP"),
    ("variant.getAttributes().S > 10", "FFFFFPPFFFFFFFF"),
    ("variant.getAttributes()[\"S\"] == \"30\"", "FFFFFPFFFFFFFFF"),
    ("variant.getAttributeAsString(\"S\", \"0\") > 10", "FFFFFPPFFFFFFFF"),
    ("variant.getAttributeAsDouble(\"S\", 0) < 60", "PPPPPPFE"),
    ("variant.getAttributeAsDoubleList(\"S\", 0).size() == 2", "FFFFFFFE"),
    ("variant.getAttributeAsStringList(\"S\", \"\").indexOf(\"5\") == 1", "FFFFFFFFFFFPFFF"),
    ("[\"0\", \"30\"].indexOf(VALUE) >= 0", "FPFFFPFFFFFFFFF"),
    ("({ \"0\": 1, \"30\": 1 })[VALUE] == 1", "FPFFFPFFFFFFFFF"),
    ("VALUE in { \"0\": 1, \"30\": 1 }", "FPFFFPFFFFFFFFF"),
    ("/^[0-9.]+$/.test(VALUE)", "FPPPPPPPPFFFFFF"),
    ("var x = VALUE; x > 10 || x == null", "PFFFFPPFFFFFFFF"),
    ("var x = VALUE || 0; x < 60", "PPPPPPFFFFFFPPP"),
    ("var x = VALUE; (x || 0) < 60", "PPPPPPFPPPPPPPP"),
    ("var x = VALUE, m = 60; (x || 0) < m", "PPPPPPFFFFFFPPP"),
    ("var x = VALUE, m = 30; (x || 100) > m", "PFFFFFPFFFFFFFF"),
    ("var x = VALUE; x = x || 0; x * 2 < 60", "PPPPPFFFFFFFPPP"),
    ("function f(a) { return (a || 0) < 60 } f(VALUE)", "PPPPPPFPPPPPPPP"),
    ("function f(a, b) { return (a || b) < 60 } f(VALUE, 0)", "PPPPPPFPPPPPPPP"),
    ("function f(a) { return a ? a : 0 } f(VALUE) < 60", "PPPPPPFFFFFFPPP"),
    ("function f(k, d) { var a = variant.getAttribute(k); return a == null ? d : parseFloat(a) } f(\"S\", 0) < 60", "PPPPPPFFFFFFFPP"),
    ("var g = variant.getGenotype(0); g.getDP() > 5", "PFFFPFFFPFFFPFF"),
    ("var g = variant.getGenotype(0); (g.getDP() || 0) > 5", "PFFFPFFFPFFFPFF"),
    ("var g = variant.getGenotype(0); (g && g.getDP()) > 5", "FFFFFFFFFFFFFFF"),
    ("var g = variant.getGenotype(0); (g ? g.getDP() : 0) > 5", "PFFFPFFFPFFFPFF"),
    ("var g = variant.getGenotype(0); g.hasDP() && g.getDP() == 0", "FPFFFPFFFPFFFPF"),
    ("var g = variant.getGenotype(9); g != null && g.getDP() > 5", "FFFFFFFFFFFFFFF"),
    ("var g = variant.getGenotype(\"B\"); (g && g.getDP()) > 5", "FFFFFFFFFFFFFFF"),
    ("(VALUE || 100) > \"3\" * 10", "PPPFFFPPPPPPFFF"),
    ("(VALUE || 100) % (\"1\" + 1) == 1", "PPPFFFPPPPPPPFF"),
    ("((VALUE || 100) | (true ? 0 : 1)) == 0", "FPPPFFFPPPPPFFP"),
    ("try { variant.getAttributeAsInt('S', 7) == 7 } catch (e) { false }", "PFFFFFFFPFFFFFF"),
    ("this + Object.create(this) == \"[object global][object Object]\"", "PPPPPPPPPPPPPPP"),
    (
        "variant.hashCode() >= 0 && variant.type.hashCode() >= 0 && header.hashCode() >= 0",
        "PPPPPPPPPPPPPPP",
    ),
];

/// `EVEN` stands for a condition that every second record meets.
const RESULTS: &[(&str, &str)] = &[
    ("EVEN", "PFP"),
    ("EVEN;", "PFP"),
    ("EVEN; var x = 1;", "PFP"),
    ("var x = EVEN;", "FFF"),
    ("EVEN; function f() { return 5 }", "PFP"),
    ("EVEN; ;", "PFP"),
    ("EVEN; {}", "PFP"),
    ("EVEN; if (false) 5;", "PFP"),
    ("EVEN; if (true) 5; else 6", "FFF"),
    ("if (EVEN) true; else false", "PFP"),
    ("if (EVEN) { true }", "PFP"),
    ("EVEN; for (var i = 0; i < 2; i++) i == 1;", "PPP"),
    ("EVEN; for (var i = 0; i < 2; i++) { var y = i; }", "PFP"),
    ("for (var i = 0; i < 3; i++) { if (i == 2) break; EVEN }", "PFP"),
    ("EVEN; for (var k in { a: 1 }) k;", "FFF"),
    ("EVEN; for each (var v in [true]) v;", "PPP"),
    ("EVEN; while (false) 5;", "PFP"),
    ("var n = 0; do { n++; n == 2 } while (n < 2)", "PPP"),
    ("switch (variant.getStart() % 3) { case 0: true; break; case 1: false; default: true }", "PPP"),
    ("EVEN; switch (1) { case 1: 5 }", "FFF"),
    ("EVEN; try { null.x } catch (e) { }", "PFP"),
    ("EVEN; try { null.x } catch (e) { false }", "FFF"),
    ("try { EVEN } catch (e) { } finally { var z = 1; }", "PFP"),
    ("try { false } finally { EVEN }", "PFP"),
    ("a: { EVEN; break a; }", "PFP"),
    ("EVEN; with ({}) var w = 1;", "PFP"),
    ("with ({ q: EVEN }) q", "PFP"),
    ("eval(\"EVEN\")", "PFP"),
    ("EVEN; eval(\"var x = 1\")", "FFF"),
    ("EVEN; print", "FFF"),
    ("EVEN; debugger", "PFP"),
    ("EVEN; if (true) debugger; else 5;", "PFP"),
    ("\"use strict\"; EVEN; debugger;", "PFP"),
    ("\"EVEN\"", "FFF"),
    ("1", "PPP"),
    ("1.5", "PPP"),
    ("-1", "FFF"),
    ("\"true\"", "FFF"),
    ("new Boolean(true)", "FFF"),
    ("EVEN; null", "FFF"),
    ("EVEN; undefined", "FFF"),
    ("variant.getStart() - 101", "FFP"),
    ("if (typeof n == \"undefined\") n = 0; n++; n % 2 == 0", "FPF"),
    ("var a = [3, 1, 2]; a.sort(); a[0] == 1", "PPP"),
    ("false, EVEN", "PFP"),
    ("variant.getSampleNames().hashCode() == 65", "PPP"),
    ("variant.getAttributes().hashCode() == (variant.hasAttribute(\"S\") ? \"S\".hashCode() ^ \"0\".hashCode() : 0)", "PPF"),
    ("Array.prototype.indexOf.call(variant.getSampleNames(), \"A\") == -1", "PPP"),
    ("Array.prototype.indexOf.call(variant.getContig().getBytes(), 49) == -1", "PPP"),
    ("function f(a) { if (0) eval('1'); return (a || 9) ^ a } f(variant) == 0", "PPP"),
    ("function f(a) { return (a || 9) ^ a; eval('1') } f(variant) == 0", "PPP"),
    ("function f(a) { if (0) eval; return (a || 9) ^ a } f(variant) == 9", "PPP"),
    ("function f(a, b) { return (a || 9) >> (b = null) } f('T', 1) == 9", "PPP"),
    ("function f(n) { return n - n++ } f(2) == 0", "PPP"),
    ("function f(n) { return n + (n = 5) + n } f(2) == 12", "PPP"),
    ("function f(a, b) { if (a != (a = b)) return a; return 0 } f(1, 2) == 2", "PPP"),
    ("function f(o) { return 'x' in (o = {x: 1}) && !(o in (o = {})) } f('y')", "PPP"),
];

const FINALLY: &[(&str, &str)] = &[
    ("function f() { try { try { throw 1 } catch (e) { throw 2 } finally { try { throw 3 } catch (e) { } } return 0 } catch (o) { return o == 2 } } f()", "PPP"),
    ("function f() { try { return EVEN } finally { try { missing() } catch (e) { } } } f()", "PFP"),
    ("function f() { try { missing() } catch (e) { return EVEN } finally { try { missing() } catch (e) { } } } f()", "PFP"),
    ("function f() { try { return false } finally { try { missing() } catch (e) { return EVEN } } } f()", "PFP"),
    ("function f() { for (var i = 0; i < 9; i++) { try { if (i == 3) return i; continue } finally { try { missing() } catch (e) { } } } } f() == 3", "PPP"),
    ("function f() { try { return } finally { try { missing() } catch (e) { } } return 1 } f() === undefined", "PPP"),
    ("function f() { try { try { return 1 } finally { try { missing() } catch (e) { } throw 5 } } catch (e) { return e == 5 } } f()", "PPP"),
    ("function f(n) { try { return n ? f(n - 1) : EVEN } finally { try { missing() } catch (e) { } } } f(3)", "PFP"),
    ("function bad() { try { missing() } catch (e) { } } function f() { try { return EVEN } finally { bad() } } f()", "PFP"),
    ("try { throw 1 } catch (e) { throw 2 } finally { try { throw 3 } catch (e) { } }", "E"),
    ("var r; try { try { missing() } catch (e) { throw EVEN } finally { try { missing() } catch (e) { } } } catch (e) { r = e } r", "PFP"),
    ("try { EVEN } finally { try { missing() } catch (e) { } }", "PFP"),
    ("var n = ''; for (var i = 0; i < 4; i++) { try { if (i == 1) continue; if (i == 2) break; n += i } finally { n += 'f' } } n == '0fff'", "PPP"),
    ("var n = ''; for (var i = 0; i < 4; i++) { try { try { if (i == 1) continue; n += i } finally { n += 'a' } if (i == 2) break } finally { n += 'b' } } n == '0abab2ab'", "PPP"),
    ("var n = ''; for (var i = 0; i < 4; i++) { try { n += 't' } finally { try { if (i == 1) continue; if (i == 2) break; n += i } finally { n += 'a' } } } n == 't0atata'", "PPP"),
    ("function f() { try { try { return EVEN } finally { a: try { return 5 } finally { break a } } } finally { try { missing() } catch (e) { } } } f()", "PFP"),
    ("function f() { try { try { return 5 } finally { try { return EVEN } finally { } } } finally { try { missing() } catch (e) { } } } f()", "PFP"),
    ("function f() { try { try { if (EVEN) return 1; return 2 } finally { try { missing() } catch (e) { } } } finally { try { missing() } catch (e) { } } } f() == 1", "PFP"),
];

const SYNTAX: &[(&str, &str)] = &[
    ("true;\nvar b = \"3\"; \"1\"+(b--) == \"13\"", "PPP"),
    ("true;\nvar b = \"3\", c = +((b++))+(++b)+ +(b--); c == 13", "PPP"),
    ("true;\nfunction f(a,b){return(a||b)<3} f(0,2)", "PPP"),
    ("true;\nfunction f(a,b){if(a)return 1;else(a||b)<3;return typeof(a||b)} f(0,2) == \"number\"", "PPP"),
    ("true;\nfunction f(n) { var r = 5\nn - (n = 9)\nreturn r + n } f(1) == 14", "PPP"),
    ("true;\nvar a = 1\nvar b = 2", "PPP"),
    ("true;\nvar a = 1\n(true)", "E"),
    ("true;\nvar a = 1 var b = 2", "refused"),
    ("true;\na: for (;;) { for (;;) { break a } }", "PPP"),
    ("true;\nfor each (var x in [1]) x == 1", "PPP"),
    ("true;\ntry { null.x } catch (e if e == 1) { } catch (e) { true }", "PPP"),
    ("true;\nfunction f(x) x > 1; f(2)", "PPP"),
    ("true;\nfunction f(x) { return\nx } f(2) === undefined", "PPP"),
    ("true;\nvar o = { get a() { return true }, set a(v) { }, \"b\": 1, 2: 3, if: 4 }; o.a && o.if == 4", "PPP"),
    ("true;\nvar r = /[/]\\/x/g; r.test(\"//x\")", "PPP"),
    ("true;\nvar a = 4, g = 2; a /g/ 2 == 1", "PPP"),
    ("true;\n010 == 8 && 0x1F == 31 && .5e1 == 5", "PPP"),
    ("true;\n\"a\\u0041\\x41\\101\" == \"aAAA\"", "PPP"),
    ("true;\nvar a = 1; a\n++a; a == 2", "PPP"),
    ("true;\nvar a = 1\n\\u0061++\na == 2", "PPP"),
    ("true;\nvar a = \"1\"\na++\na == 2", "PPP"),
    ("true;\nvar a = 1\ntypeof java == \"object\"", "PPP"),
    ("true;\nif (true) function f() { }", "refused"),
    ("true;\nif (true) { function f() { return true } } f()", "PPP"),
    ("\"use strict\"; if (true) { function f() { } }", "refused"),
    ("\"use strict\"; var o = 010;", "refused"),
    ("\"use strict\"; with ({}) { }", "refused"),
    ("true;\nlet a = 1", "refused"),
    ("true;\nconst a = 1", "refused"),
    ("true;\nvar f = (a) => a", "refused"),
    ("true;\nclass A { }", "refused"),
    ("true;\nvar a = `x`", "refused"),
    ("true;\nfor (var x of [1]) { }", "refused"),
    ("true;\nvar a = [...[1]]", "refused"),
    ("true;\nvar a = { b }", "refused"),
    ("true;\nvar a = 2 ** 3", "refused"),
    ("true;\nfunction f(a = 1) { }", "refused"),
    ("true;\nreturn true", "refused"),
    ("true;\nbreak", "refused"),
    ("true;\nvar a = {", "refused"),
    ("true;\nvar a = \"x", "refused"),
    ("true;\n1 = 2", "refused"),
    ("true;\nnew.target", "refused"),
    ("true;\n<!-- a comment\ntrue", "refused"),
    ("true;\n# a comment\ntrue", "refused"),
    ("true;\nvar \\u0061b = 1; ab == 1", "PPP"),
    ("true;\nvariant.getContig().l\\u0065ngth() == 1", "PPP"),
];
