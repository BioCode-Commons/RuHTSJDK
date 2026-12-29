# Script filters

`JavascriptVariantFilter` and `JavascriptSamRecordFilter` evaluate a JavaScript
program for every record. HTSJDK runs it with Nashorn, which gives a script the
Java objects themselves. RuHTSJDK runs it with Boa, without a JVM. The script
gets objects with the same methods. Each method calls the native code when the
script calls it, so unused fields cost nothing.

| Filter | Variables | Effect of the result |
| --- | --- | --- |
| `JavascriptVariantFilter` | `header`, `variant` | `true` or a number whose integer part is 1 passes |
| `JavascriptSamRecordFilter` | `header`, `record` | the same |

Any other result, such as a string or an object, rejects the record. The result
is the value of the last expression statement that ran, wherever it is:

```js
var keep = variant.isSNP();
keep;
if (!keep) { print("dropped " + variant.getStart()); }
```

Here `keep;` gives the result for a SNP, because the last line then runs no
expression. For any other record the call of `print` comes last, and its result
rejects the record. A variable declaration has no value. An expression
statement in a `finally` block counts like any other.

Global variables keep their values from one record to the next. The exception are
`variant`, `record` and `header`. A declaration such as `var variant;` hides the
record, as in Nashorn. Use a separate
filter for each worker. Only run trusted scripts. A loop limit of 10,000,000
iterations stops runaway loops, and is not a sandbox.

A script with more than about 25 parentheses inside of each other, or a chain of
more than 250 operators, runs on a thread of its own, which has a larger stack: 16,
40 or 136 MB, as the script needs it. The constructor checks that the system
provides this and another 64 MB, for example under `ulimit -v`, and a further
thread under `ulimit -u`. Otherwise it returns an error that names the size, and no
record has been read yet. A chain of thousands of operators needs more to become a
program, about 250 MB in all for 3,000 of them. If the memory ends during that, or
later while the script runs, the process ends.

A function that calls itself through `eval` or through a function given to
`replace` uses the stack of the thread that calls the filter. The usual 8 MB are
enough for more than 600 such calls inside of each other. A smaller stack, for
example after `ulimit -s 2048`, can overflow, which ends the process.

## The rule for differences

A script that works with HTSJDK gives the same result here, or it ends with an
error that names the reason. A `catch` block can't suppress that error. The
exceptions are listed under "Differences from Nashorn".

## What a script can use

- ECMAScript 5.1 with the additions of Nashorn: `for each (x in list)`,
  `catch (e if condition)`, `function f(x) x * x` and functions declared inside
  of blocks. A script with later syntax, such as `let` or `=>`, is an error, as
  in Nashorn. Later functions, such as `Array.prototype.includes` or `Map`,
  don't exist.
- Every method in the tables below that is not listed as unavailable, with the
  overloads of HTSJDK. A getter is also a property: `variant.start`,
  `record.mappingQuality`, `genotype.DP`.
- The setters of `SAMRecord`, as methods and as properties. They change the
  record that the caller goes on with. Use `filterOutMut` for that. `filterOut`
  tests a copy. Assignments to the elements of `getReadBases()` and
  `getBaseQualities()` change the record as well.
- Lists, sets, maps, iterators and arrays with their reading methods, `length`
  and element access. The entries of a map are also properties. A list that a
  method has made for the script can also be changed and sorted.
- Streams, except `collect` and `flatMap`. A function of the script serves as a
  predicate, function or comparator.
- `for (i in list)` with numeric positions.
- `print`, `Java.from`, and the methods of `java.lang.String`, `Number` and
  `Boolean` on the values of the script, for example `equals`, `matches`,
  `replaceAll`, `contains`, `hashCode` and `intValue`.
- The patterns of `java.util.regex` in `matches`, `replaceAll` and `replaceFirst`,
  with the messages of `PatternSyntaxException`. All other methods that take a
  pattern, namely `split`, `replace`, `match` and `search`, and `RegExp` follow
  JavaScript, as in Nashorn, also for a text that comes from the record. So
  `name.split(".")` cuts at each dot, and in `name.replaceAll(".", "")` the dot
  means any character. A `RegExp` as the first argument of `replaceAll` counts as its
  text, with the slashes: `name.replaceAll(/:/g, "")` looks for `/:/g`. Write
  `name.replace(/:/g, "")` or `name.replaceAll(":", "")`.
- `lastIndex` of an expression with the flag `g`, as Nashorn moves it: `search` begins
  there and moves it like `exec`, `replace` begins with 0 and goes behind each empty
  match after its new text, and with a negative value `exec` and `test` find nothing. An
  expression that the script keeps in a global variable has it for the next record.
- `getMessage()`, `toString()` and `getClass().getName()` of a caught Java
  exception.
- `RegExp.$1` and its like, and `eval(text)`.

The local time of `Date` is UTC unless the application calls
`Iso8601Date::setDefaultTimezone`. The function given there should return the
standard offset for a time before 1900, as Java does. The name of the time zone in
the text of a date, as in `GMT-0400 (EDT)`, comes from
`Iso8601Date::setDefaultTimezoneName`, a function with the zone's names for standard
and for daylight time. As in Nashorn, the text has the second one whenever the offset
isn't the present standard offset, so also for a different offset in the past.
Without both functions the name is `UTC`.

## What is rejected before the first record

The constructor returns an error with the number of the line when a script uses

- `Java.type` and other members of `Java`, `Packages`, `JavaImporter`,
  `JSAdapter`, or a package such as `java`, `javax`, `org` or `com`, also in the
  form `this.Java`,
- `load`, `loadWithNewGlobal`, `quit`, `exit`, `context` or `engine`,
- a method marked "rejected at once" in the tables, or `localeCompare`,
- `eval` other than in a call `eval(text)`, the constructor `Function`, or
  `arguments` outside of a function,
- `__noSuchProperty__`, `__noSuchMethod__`, `__LINE__`, `__FILE__` or `__DIR__`,
- an assignment to an element of an array or a list of the record, for example
  `genotype.getAD()[0] = 1`, as far as the source shows it,
- an object after `new Class()`, which would implement a Java class,
- syntax that Nashorn rejects, also in regular expressions: lookbehind as in
  `/(?<=a)b/`, named groups, a quantifier for a condition as in `/\b+/`, and a class
  at the end of a range as in `/[\w.-\d]/`. Two things that Nashorn accepts are
  also refused: the character U+180E as white space, and a reserved word with an
  escape as a name, such as `v\u0061r`,
- jumps to different places out of two `finally` blocks inside of each other, as
  in `try { try { if (a) continue; break } finally { } } finally { }`, because
  the engine mixes them up. `break`, `continue`, `return` and each label count as
  different places,
- a new value for a variable of a function in a `case` behind `default`, as in
  `switch (a) { default: b; case (b = 2): }`. Nashorn can give the variable its
  old value again,
- statements behind a `switch` with `default` where each case ends with a `return`
  or `throw`, but a `break` in between leads out of it, as in
  `switch (a) { default: if (b) break; return 1 } return 2`. Nashorn never runs
  them, so that this gives `undefined` or a loop without an end,
- a condition that ends with a constant behind a comma, as in `(a, 1) ? b : c` or
  `while (a, false)`. Nashorn can forget `a` or mix up the types of `b` and `c`.
  `if (a, 1)` is right. Write `a` as a statement of its own,
- a `break` in a `finally` block that leaves a `switch`, a labelled statement or a
  loop without an end, if a variable of the function gets a new value there, as in
  `finally { x: { if (a) break x; n = 1 } }`. Nashorn can give the variable a wrong
  value. This also rejects a harmless form,
  `finally { switch (a) { case 1: n = 1; break; default: n = 2 } }` in a function.
  Put such a `switch` behind the `try` statement, or into a function that returns
  the value,
- more than about 3,000 parentheses, array literals or calls inside of each
  other, 1,300 functions, or a chain of 30,000 operators. Nashorn overflows its
  stack much earlier, for example at 1,500 terms of `a || b || c`.
  From about 20 `switch` statements with `default` inside of each other, the
  engine needs twice the time for each further one.

A name counts only where the script reads it. A name that the script defines
itself, a key, a label, a string, a comment and `typeof java` are no reason to
reject it. Neither is code that never runs because of a constant condition, such
as `if (typeof java === "undefined")`, code after a `return`, or a function that
nothing mentions. Code that never runs for another reason still counts.

## What ends a script when it gets there

The caller has then already seen the earlier records. The message begins with the
number of the line, as in `Line 3: …`. An error of the script itself ends with
`in <eval> at line number 3`, as in Nashorn. Where the engine only knows that an
error is behind some place of the function, it is `at line number 3 or later`.

- Anything of the list above that the source doesn't show, for instance
  `this["Ja" + "va"]` or `variant["get" + name]()`.
- A method marked "rejected when reached" in the tables, and reflection beyond
  the class name.
- A change of an array, list, set or map that belongs to the record or to the
  header, except for `getReadBases()` and `getBaseQualities()`. HTSJDK would
  change the record with it. For elements of arrays and lists this is noticed at
  the end of the call.
- A setter of a `SAMRecord` that the script has kept from an earlier call.
  Whether HTSJDK still writes the change depends on the caller.
- `eval` of a text that declares `variant`, `record` or `header`.
- A date that isn't in the format of ECMAScript 5.1, such as `2016/08/23`.
- `stack`, `lineNumber` and `fileName` of an error.
- A function of `Array.prototype` that Nashorn doesn't run for a Java object or
  runs in another way: `lastIndexOf`, `pop`, `push`, `reverse`, `shift`, `sort`,
  `splice`, `toLocaleString` and `unshift`, as well as `map` for a map, and `join`
  and `map` for a set. `slice` gives `undefined` for a list, a map and an array of
  bytes, short integers or floats, as in Nashorn. `list.slice` doesn't exist in
  either. Use `Java.from(list)` to get an array of the script.
- `matches`, `replaceAll` or `replaceFirst` with a pattern, text or replacement that
  has half of a surrogate pair, or with a result that has one, as when
  `replaceAll("", "-")` divides a character above U+FFFF. The same holds for groups
  inside of each other to a depth of more than 240, character classes to one of more
  than 220, and a search of more than 20 million steps and another 500 for each
  character of the text, or with more than 16,376 ways to go back, 32 for each
  character of a text above 512 characters. Java can accept such a pattern.
- A regular expression of JavaScript that has another answer in Nashorn than in
  ECMAScript, or can have one. The message names the expression and the reason. A
  `catch` can't hide it. An expression runs only if all its elements are on the list
  in `script/forms.rs`, in the places where they are. Each row of this list was
  compared with Picard. What isn't on it ends the script, and so do some combinations
  of elements. This concerns
  - a reference to a group that can be without a text, as in `/(a)?\1b/`, or to the
    group that it is in, and a quantifier for a reference to a later group or to one in
    `(?!...)`,
  - a repeated part that tries the empty text before others, as in `/(?:a??)*/` or
    `/(?:|a)+/`, and a quantifier for a part that ends with a lazy `+`, as in
    `/(?:a+?)*/`,
  - a repeated part that has a group, can match the empty text and must match at least
    once, as in `/(a?){2}/`, `/(a?){1,3}/` or `/((?:a+|b+)*)+/`. It runs without the
    group, with `*`, and with `+` for one symbol, as in `/(\w*)+/`,
  - a count from 2 on for a part that matches the empty text only in some places or
    before others, as in `/(?:(?!,)a?){2}/` or `/(?:a??){2}/`,
  - groups that Nashorn fills in another way, if the script reads the groups of a
    match: one that the last repetition has left out, as in `/(?:(a)|b)+/` for `ab`,
    one that can match the empty text in an optional part, as in `/(a*)?/`, one of a
    condition in a repeated part that can match the empty text, as in
    `/(?:(?=(\d+))M?)*/`, and one behind a condition with a group, as in
    `/(?=.*(\d))(\w+)/`. `test`, `search`, `match` with the flag `g` and `replace`
    without a `$` in the new text read none,
  - `split` with `\b` for a text that ends with a word, and with `^` or `\B` in a
    condition such as `(?!^)`, where Nashorn adds an empty text,
  - `^` with the flag `m` for a text that ends with a line break,
  - `\s` and `\S` for a text with U+180E, and the flag `i` for 48 letters whose other
    case is another one in Nashorn, such as U+017F, U+0131, U+00B5 and U+03C2,
  - repeated parts inside of each other that the script engine mixes up: one round of the
    inner one can match in several ways, and it has a group or a count, as in
    `/(?:(\d+[MID]?)+,)+/` or `/(?:(?:\d+\w){1,2},)+/`, or it can match the empty text, as
    in `/(?:(?:\w*)*,)+/`. See below how to write them,
  - parentheses inside of each other to a depth of more than 255, or of more than 127
    if some of them are optional parts in a repeated part,
  - `\u` with braces, as in `/\u{61}/`, and a symbol above U+FFFF as two escapes, as
    in `/\ud83d\ude00/`, or half of it before another `\u`. The symbol itself runs,
  - a range that begins with a class behind a symbol, as in `/[+\w-.]/`. Write
    `/[+\w.-]/`,
  - a count above 100000, and digits behind a brace that are no count, as in `/a{1b}/`,
  - `\8`, `\9` or a digit beyond ASCII right behind a reference, as in `/(a)\1\9/`,
    and `\b` or `\B` behind a reference that can match the empty text, as in
    `/(a*)\1\b/`,
  - `split` with an expression that can match the empty text, in a script that also has
    `RegExp.$1`, `RegExp.leftContext` or their like,
  - a digit after `\0`, and an expression that Nashorn rejects in `new RegExp`,
  - a count for a condition, or behind another quantifier, if a group begins right behind
    it, as in `/a${2}(b)/`. A capturing group or a group such as `(?:b)` counts here.
    A lookahead such as `(?=b)` does not. An unmatched parenthesis still gives a syntax error.
- More than 2000 calls inside of each other. Nashorn stops at a depth between
  1000 and 12000, and a script can catch that.
- An operand made with `&&` or `||`, if it isn't known whether Nashorn converts it
  and the results differ, or only one of the two ways changes something or throws an
  exception. See the next section.

## Repeated parts inside of each other

A repeated part with a group or a count runs inside of another repeated part if each of
its rounds can match in only one way from the place where it begins. This is so if

- what comes after a part with a quantifier begins with a symbol that this part can't
  match, and the last thing in the round has no quantifier, or a fixed count,
- alternatives begin with different symbols, and none is empty,
- no quantifier is lazy, as in `\d+?`.

Upper and lower case count as the same letter, with or without the flag `i`. Thus
`/(?:(\d+[MID])+,)+/`, `/(?:(\w+:){2},)+/` and `/(?:(A|C|G|T)+\d)+/` run.
`/(?:(\d+[MID]?)+,)+/`, `/(?:(\d+\w)+,)+/` and `/(?:(a|ab)+,)+/` end the script. There
are other ways to write them:

- without the group in the inner part, if `+`, `*` or `?` is its quantifier, as in
  `/(?:(?:\d+[MID]?)+,)+/`,
- without the outer repetition, which the script does itself: `/(\d+[MID]?)+,/g` with
  `exec` in a loop finds one part after the other.

A repeated part that has nothing but another one, as in `/^(?:[A-Z]+)*\d$/`, or one that
can divide a text in many ways, can take twice the time for each further symbol of a text
without a match. For 40 symbols it practically never ends. Nashorn has the same limit for
most of these expressions, but answers some of them at once. Write `/^[A-Z]*\d$/`.

## Conditions that Nashorn converts to numbers

Nashorn knows the types of some expressions in advance and then converts a value
before it tests it. Two forms have a different result than in other engines.

`-x` and `+x` as a condition are converted to a 32-bit integer. With `AF=0.5`,
the script `if (+variant.getAttribute("AF")) { true }` rejects the record. This
is the same here.

`a && b` and `a || b` as an operand of an arithmetic operator, a bit operator or
a comparison can have their parts converted before the test. Then `"0"`,
`"0.000"`, `"."` and a genotype are false, which are true as values. The usual
default is not concerned: `(variant.getAttribute("FS") || 0) < 60` gives the same
result either way, also for `FS=0.000`. These examples show the difference:

| Condition | In Nashorn |
| --- | --- |
| `(x \|\| 100) > 30` with `x = "0"` | True. `x` is converted, so it is false and 100 counts. |
| `(x \|\| 100) > limit` with `x = "0"` | False if `limit` is a variable of the script. The text `"0"` counts. |
| `(g && g.getDP()) > 10` with a genotype `g` | False for every depth, because a genotype isn't a number. `(g ? g.getDP() : 0) > 10` compares the depth. |
| `(x \|\| 7) \| 0` | The value counts, but in `(x \|\| 7) \| 1` the integer. |

Nashorn converts the parts

- after `+`, `-` and `~`,
- before `<`, `>`, `<=` and `>=` if a constant number follows, and before `/`,
  `%`, `*`, `-` and the bit operators if any constant follows. A local variable or
  parameter that only holds numbers counts like a constant,
- after these operators if the source shows that the left side is a number, such
  as a constant, `n * 2`, `i++` or `a > b`,
- but not next to `==`, `+` or a call, and for `*` and `-` not where the result is
  returned, tested, passed to a function or compared by `==` with something else
  than a number. A `return` that goes through a `finally` block converts them.

This also holds for a calculation inside of such an operand: in
`((60 - (x || 0)) || 1) | n` the parts are integers as well.

The script engine here follows these rules. It doesn't always know the type of a
parameter or a local variable that holds different kinds of values, or that has no
value yet on one of the ways through the function. It then calculates both results
from the same values, and the script stops with an error if they differ. An object
with a `valueOf` function of its own can notice the second calculation.
`x ? x : 0` avoids the question.

## Differences from Nashorn

These differences give another value without an error.

| Subject | Here |
| --- | --- |
| Integer and Double | Java distinguishes `Integer` 3 from `Double` 3.0, and a List of integers doesn't contain 3.0. Here numbers are compared by value. See the example below. The `hashCode` of a whole number is that of an `Integer`, and the one of a float attribute that of a `Double`. |
| `java.lang.Long` | A number. In Nashorn it is an object: `typeof` gives `object`, `===` and `equals` with a number are false, and it has no `toFixed`. A bit operator limits a value beyond 32 bits instead of taking the lower bits. This concerns `getUnsignedIntegerAttribute`, unsigned `I` values above 2147483647, `getReferenceLength`, `getTime`, `count`, and `Math.abs`, `ceil`, `floor`, `max` and `min` of booleans. |
| Text of a List of doubles | `[1.0, 1.0E-5]` as in Java. Integers that the script adds to such a list also get a fraction, and doubles that it adds to another list don't. |
| Identity of objects | As in HTSJDK, a record has one object for each allele, genotype, list of alleles, and AD or PL array, and alleles of one base are the same objects for all records. Other objects can be new for every call: maps, sets, lists of names, lists and arrays of an attribute, `CommonInfo`, header lines from a collection, and longer alleles of a record made by `subContextFromSample`. Compare them with `equals`. `hashCode` and `toString` of an object without its own text differ from run to run in Java too, and so does the `hashCode` of anything with an enum in it, such as a `Cigar`, an `INFO` or `FORMAT` header line, or the set of flags. |
| `variant` and `record` | Properties of the global object, so `"variant" in this` is true. |
| Methods of Java objects | Functions of the script engine, with `name`, `length`, `call` and `apply`. |
| `Date` under another name | After `var D = Date`, `new D(text)` reads a text without a zone as local time and accepts other formats, and `new D(year, month)` can be wrong by the difference of two offsets in the hours around a change of the clocks. |
| `delete` | `delete variant.start` gives `true` and has no effect. `delete array[0]` of a Java array gives `false`. |
| `n in variant.getGenotypes()` | True for every number that is not negative. |
| Order of `getSAMFlags()` | The order of the bits. In Java it varies between runs. |
| `getClass()` | Names the class in the tables, for instance `SAMRecord` where HTSJDK uses `BAMRecord`. |
| Script errors | The engine words its own messages differently: `not a callable function` instead of `variant.x is not a function`. The reason why a script isn't one is the cause of the error, with the class of Java and a text of this parser. The number of the line can be followed by `or later`. |
| Java patterns of `matches`, `replaceAll` and `replaceFirst` | A group that repeats thousands of times, as in `(a\|b)*` for a long text, overflows the stack in Java. Here it gives the result. The message of a `NullPointerException` is missing. |
| Regular expressions of the script | `source`, `global`, `ignoreCase` and `multiline` aren't properties of the expression itself, so `r.hasOwnProperty("source")` is false. `RegExp.prototype` isn't an expression. `r.flags` and `r.sticky` have a value, and `compile` ends the script. A second count behind a count, as in `a{2}{3}`, and more than about 250 groups inside of each other are an error. |
| Methods of Java for a text | They can be taken off a text: `name.matches.call(other, "a")`, `"matches" in Object(name)` and `new String("a").matches("a")` work, and `String.prototype.matches` exists. |
| Numbers as text | `toString(radix)` of a fraction or of a number above 2^53 can have other digits at the end. `Number("0b11")` is 3 instead of `NaN`, and the same holds for `"0o17"` and for the conversion by an operator. Nashorn accepts a second sign and a sign before a hexadecimal number: there `"--5"` is 5, `"-+5"` is -5 and `"-0x10"` is -16. Here they are `NaN`. |
| Very long texts | A text can grow until the memory ends, and then the process ends. Nashorn throws an exception at 2^31 characters, for example when a script doubles a text with every record. |
| Bit operators | Nashorn can take a number beyond 2^63 and `Infinity` for the largest integer, and one below -2^63 for the smallest, also in a condition such as `+x`. In an operand of a bit operator and in a condition it can multiply integers with 32 bits, for example two local variables or the result of a shift. The tests of 65536 * 65536 and of `(1 << n) * 2` with `n = 31` are then false. In the same way, `-(1 << 31)` can stay negative there, for example in a condition, as an argument or in `-(1 << 31) + n`. |
| Text of a function | Shows the script as the engine gets it, where an operator can look different. |
| Sign of zero | `0 / -1` is `0` instead of `-0`. This only shows in `1 / (0 / -1)`. |
| A float attribute of a read as a key | Nashorn doesn't find an element with a number as its name, as in `({30: 1})[record.getAttribute("XF")]`. |
| Names of functions | A function without a name that is assigned to a variable has the name of the variable. An assignment to the name of a function expression inside of it has no effect. |
| Whitespace | `trim` keeps U+180E. |
| Frozen expressions | After `Object.freeze(expression)`, a function that moves `lastIndex` throws a TypeError. Nashorn moves it. |
| Strict mode | `variant = 1` changes the variable, where Nashorn finds no such variable. `("use strict")` in parentheses has no effect. |
| Keys that begin with `__script` | `for (key in object)` leaves them out. |
| `debugger` | Never changes the result. In Nashorn it does inside of `while (true)`, where the script then has no value unless another expression statement follows. |
| `setAttribute` with a number | An integral value becomes an integer attribute, also after an addition. Nashorn passes the result of an arithmetic operation as a double, which HTSJDK rejects. A value with a fraction is rejected here too. |
| Arrays of an earlier read | A change of the bases or qualities of a read that the script has kept from an earlier call has no effect. |
| Result after an exception | With `try` statements inside of each other, Nashorn can forget the last value and give the one of a statement before. In `try { try { a; } catch (x) { } c; } catch (e) { }`, where `c` throws, the value of `a` is the result here. The same holds for `finally`. A `return` in a `try` block can also give the value of an earlier `return` in Nashorn, or none, when a `break` or `continue` in a `finally` block has cancelled that one. |
| Order of accessors | `for each` visits the properties of an object with a `get` function in the order of the source. |
| Errors in Nashorn | Some calls that Nashorn rejects work here, for instance `Math.max.apply(null, genotype.getAD())`, `with (variant)`, U+2028 inside of a text, or a comment between a label and its colon. So do some functions for which Nashorn throws a `VerifyError` when the script calls them, most of them with variables that have a value on only one way, and functions that are too large for Java. A script that catches the error of Nashorn sees the difference. |

The rule for numbers matters for `contains`, `indexOf`, `lastIndexOf`, `remove`,
`equals` and `containsValue`:

```js
var counts = variant.getAttributeAsIntList("AC", 0);   // [3]
counts.contains(3)                    // true in both
var found = false;
for (var i = 0; i <= 3; i++) if (counts.contains(i)) found = true;
found                                 // true here, false in Nashorn
```

In Nashorn a counter becomes a double after `i++`, as do `n * 1`, `n + 0` and
`parseInt("3")`. An Integer never equals a Double in Java, so the loop finds
nothing.

## Available methods

Generated from the prototypes that a script sees, and compared with the public
instance methods of the HTSJDK 5.0.0 classes. `toString`, `equals`, `hashCode` and
`getClass` exist everywhere. Enums also have `name`, `ordinal` and `compareTo`.

| Class | Methods |
| --- | --- |
| `AlignmentBlock` | `getLength`, `getReadStart`, `getReferenceStart` |
| `Allele` | `basesMatch`, `getBaseString`, `getBases`, `getDisplayBases`, `getDisplayString`, `isBreakpoint`, `isCalled`, `isNoCall`, `isNonRefAllele`, `isNonReference`, `isPrefixOf`, `isReference`, `isSingleBreakend`, `isSymbolic`, `length` |
| `Cigar` | `containsOperator`, `getCigarElement`, `getCigarElements`, `getFirstCigarElement`, `getLastCigarElement`, `getPaddedReferenceLength`, `getReadLength`, `getReferenceLength`, `isClipped`, `isEmpty`, `isLeftClipped`, `isRightClipped`, `isValid`, `iterator`, `numCigarElements` |
| `CigarElement` | `getLength`, `getOperator` |
| `CigarOperator` | `consumesReadBases`, `consumesReferenceBases`, `isAlignment`, `isClipping`, `isIndel`, `isIndelOrSkippedRegion`, `isPadding` |
| `CommonInfo` | `filtersWereApplied`, `getAttribute`, `getAttributeAsBoolean`, `getAttributeAsDouble`, `getAttributeAsDoubleList`, `getAttributeAsInt`, `getAttributeAsIntList`, `getAttributeAsList`, `getAttributeAsString`, `getAttributeAsStringList`, `getAttributes`, `getFilters`, `getFiltersMaybeNull`, `getLog10PError`, `getName`, `getNumAttributes`, `getPhredScaledQual`, `hasAttribute`, `hasLog10PError`, `isFiltered`, `isNotFiltered` |
| `Genotype` | `countAllele`, `getAD`, `getAllele`, `getAlleles`, `getAnyAttribute`, `getAttributeAsDouble`, `getAttributeAsInt`, `getAttributeAsString`, `getDP`, `getExtendedAttribute`, `getExtendedAttributes`, `getFilters`, `getGQ`, `getGenotypeString`, `getLikelihoods`, `getLikelihoodsString`, `getLog10PError`, `getPL`, `getPhredScaledQual`, `getPloidy`, `getSampleName`, `getType`, `hasAD`, `hasAltAllele`, `hasAnyAttribute`, `hasDP`, `hasExtendedAttribute`, `hasGQ`, `hasLikelihoods`, `hasLog10PError`, `hasPL`, `hasRefAllele`, `isAvailable`, `isCalled`, `isFiltered`, `isHet`, `isHetNonRef`, `isHom`, `isHomRef`, `isHomVar`, `isMixed`, `isNoCall`, `isNonInformative`, `isPhased`, `sameGenotype`, `toBriefString` |
| `GenotypeLikelihoods` | `getAsPLs`, `getAsString`, `getAsVector`, `getLog10GQ` |
| `GenotypesContext` | `add`, `addAll`, `checkImmutability`, `clear`, `contains`, `containsAll`, `containsSample`, `containsSamples`, `decode`, `forEach`, `get`, `getMaxPloidy`, `getSampleNames`, `getSampleNamesOrderedByName`, `immutable`, `indexOf`, `isEmpty`, `isLazyWithData`, `isMutable`, `iterateInSampleNameOrder`, `iterator`, `lastIndexOf`, `listIterator`, `remove`, `removeAll`, `replace`, `retainAll`, `set`, `size`, `stream`, `subList`, `subsetToSamples`, `toArray` |
| `Iso8601Date` | `after`, `before`, `getTime` |
| `SAMFileHeader` | `clone`, `getAttribute`, `getAttributes`, `getComments`, `getCreator`, `getGroupOrder`, `getId`, `getProgramRecord`, `getProgramRecords`, `getReadGroup`, `getReadGroups`, `getSAMString`, `getSequence`, `getSequenceDictionary`, `getSequenceIndex`, `getSortOrder`, `getTextHeader`, `getValidationErrors`, `getVersion` |
| `SAMFlag` | `getDescription`, `getLabel`, `intValue`, `isSet`, `isUnset` |
| `SAMProgramRecord` | `equivalent`, `getAttribute`, `getAttributes`, `getCommandLine`, `getId`, `getPreviousProgramGroupId`, `getProgramGroupId`, `getProgramName`, `getProgramVersion`, `getSAMString` |
| `SAMReadGroupRecord` | `equivalent`, `getAttribute`, `getAttributes`, `getBarcodes`, `getDescription`, `getFlowOrder`, `getId`, `getKeySequence`, `getLibrary`, `getPlatform`, `getPlatformModel`, `getPlatformUnit`, `getPredictedMedianInsertSize`, `getProgramGroup`, `getReadGroupId`, `getRunDate`, `getSAMString`, `getSample`, `getSequencingCenter` |
| `SAMRecord` | `clearAttributes`, `clone`, `computeIndexingBinIfAbsent`, `contains`, `contigsMatch`, `deepCopy`, `getAlignmentBlocks`, `getAlignmentEnd`, `getAlignmentStart`, `getAttribute`, `getAttributes`, `getAttributesBinarySize`, `getBaseQualities`, `getBaseQualityString`, `getByteArrayAttribute`, `getByteAttribute`, `getCharacterAttribute`, `getCigar`, `getCigarLength`, `getCigarString`, `getContig`, `getDuplicateReadFlag`, `getEnd`, `getFileSource`, `getFirstOfPairFlag`, `getFlags`, `getFloatArrayAttribute`, `getFloatAttribute`, `getHeader`, `getInferredInsertSize`, `getIntegerAttribute`, `getLengthOnReference`, `getMappingQuality`, `getMateAlignmentStart`, `getMateNegativeStrandFlag`, `getMateReferenceIndex`, `getMateReferenceName`, `getMateUnmappedFlag`, `getNotPrimaryAlignmentFlag`, `getOriginalBaseQualities`, `getPairedReadName`, `getProperPairFlag`, `getReadBases`, `getReadFailsVendorQualityCheckFlag`, `getReadGroup`, `getReadLength`, `getReadName`, `getReadNameLength`, `getReadNegativeStrandFlag`, `getReadPairedFlag`, `getReadPositionAtReferencePosition`, `getReadString`, `getReadUnmappedFlag`, `getReferenceIndex`, `getReferenceName`, `getReferencePositionAtReadPosition`, `getSAMFlags`, `getSAMString`, `getSecondOfPairFlag`, `getShortAttribute`, `getSignedByteArrayAttribute`, `getSignedIntArrayAttribute`, `getSignedShortArrayAttribute`, `getStart`, `getStringAttribute`, `getSupplementaryAlignmentFlag`, `getTransientAttribute`, `getUnclippedEnd`, `getUnclippedStart`, `getUnsignedByteArrayAttribute`, `getUnsignedIntArrayAttribute`, `getUnsignedIntegerAttribute`, `getUnsignedShortArrayAttribute`, `getValidationStringency`, `getVariableBinaryRepresentation`, `hasAttribute`, `isSecondaryAlignment`, `isSecondaryOrSupplementary`, `isUnsignedArrayAttribute`, `isValid`, `overlaps`, `removeTransientAttribute`, `reverseComplement`, `setAlignmentStart`, `setAttribute`, `setBaseQualities`, `setBaseQualityString`, `setCigar`, `setCigarString`, `setDuplicateReadFlag`, `setFileSource`, `setFirstOfPairFlag`, `setFlags`, `setHeader`, `setHeaderStrict`, `setInferredInsertSize`, `setMappingQuality`, `setMateAlignmentStart`, `setMateNegativeStrandFlag`, `setMateReferenceIndex`, `setMateReferenceName`, `setMateUnmappedFlag`, `setNotPrimaryAlignmentFlag`, `setOriginalBaseQualities`, `setProperPairFlag`, `setReadBases`, `setReadFailsVendorQualityCheckFlag`, `setReadName`, `setReadNegativeStrandFlag`, `setReadPairedFlag`, `setReadString`, `setReadUmappedFlag`, `setReadUnmappedFlag`, `setReferenceIndex`, `setReferenceName`, `setSecondOfPairFlag`, `setSecondaryAlignment`, `setSupplementaryAlignmentFlag`, `setTransientAttribute`, `setUnsignedArrayAttribute`, `setValidationStringency`, `validateCigar`, `withinDistanceOf` |
| `SAMSequenceDictionary` | `assertSameDictionary`, `getReferenceLength`, `getSequence`, `getSequenceIndex`, `getSequences`, `isEmpty`, `isSameDictionary`, `md5`, `size` |
| `SAMSequenceRecord` | `clone`, `contains`, `contigsMatch`, `getAlternativeSequenceNames`, `getAssembly`, `getAttribute`, `getAttributes`, `getContig`, `getDescription`, `getEnd`, `getId`, `getLengthOnReference`, `getMd5`, `getSAMString`, `getSequenceIndex`, `getSequenceLength`, `getSequenceName`, `getSpecies`, `getStart`, `hasAlternativeSequenceNames`, `isSameSequence`, `overlaps`, `withinDistanceOf` |
| `SAMValidationError` | `getMessage`, `getReadName`, `getRecordNumber`, `getSource`, `getType` |
| `VCFContigHeaderLine` | `getContigIndex`, `getGenericFields`, `getID`, `getKey`, `getSAMSequenceRecord`, `getValue`, `shouldBeAddedToDictionary` |
| `VCFFilterHeaderLine` | `getDescription`, `getGenericFields`, `getID`, `getKey`, `getValue`, `shouldBeAddedToDictionary` |
| `VCFFormatHeaderLine` | `equalsExcludingDescription`, `getCount`, `getCountType`, `getDescription`, `getID`, `getKey`, `getSource`, `getType`, `getValue`, `getVersion`, `isFixedCount`, `sameLineTypeAndName`, `shouldBeAddedToDictionary` |
| `VCFHeader` | `getColumnCount`, `getContigLines`, `getFilterHeaderLine`, `getFilterLines`, `getFormatHeaderLine`, `getFormatHeaderLines`, `getGenotypeSamples`, `getHeaderFields`, `getIDHeaderLines`, `getInfoHeaderLine`, `getInfoHeaderLines`, `getMetaDataInInputOrder`, `getMetaDataInSortedOrder`, `getMetaDataLine`, `getNGenotypeSamples`, `getOtherHeaderLine`, `getOtherHeaderLines`, `getSampleNameToOffset`, `getSampleNamesInOrder`, `getSequenceDictionary`, `getVCFHeaderVersion`, `hasFilterLine`, `hasFormatLine`, `hasGenotypingData`, `hasInfoLine`, `isWriteCommandLine`, `isWriteEngineHeaders`, `samplesWereAlreadySorted` |
| `VCFHeaderLine` | `getKey`, `getValue`, `shouldBeAddedToDictionary` |
| `VCFInfoHeaderLine` | `equalsExcludingDescription`, `getCount`, `getCountType`, `getDescription`, `getID`, `getKey`, `getSource`, `getType`, `getValue`, `getVersion`, `isFixedCount`, `sameLineTypeAndName`, `shouldBeAddedToDictionary` |
| `VariantContext` | `calcVCFGenotypeKeys`, `contains`, `contigsMatch`, `emptyID`, `extraStrictValidation`, `filtersWereApplied`, `fullyDecode`, `getAllele`, `getAlleleIndex`, `getAlleleIndices`, `getAlleles`, `getAltAlleleWithHighestAlleleCount`, `getAlternateAllele`, `getAlternateAlleles`, `getAttribute`, `getAttributeAsBoolean`, `getAttributeAsDouble`, `getAttributeAsDoubleList`, `getAttributeAsInt`, `getAttributeAsIntList`, `getAttributeAsList`, `getAttributeAsString`, `getAttributeAsStringList`, `getAttributes`, `getCalledChrCount`, `getChr`, `getCommonInfo`, `getContig`, `getEnd`, `getFilters`, `getFiltersMaybeNull`, `getGLIndecesOfAlternateAllele`, `getGLIndicesOfAlternateAllele`, `getGenotype`, `getGenotypes`, `getGenotypesOrderedBy`, `getGenotypesOrderedByName`, `getHetCount`, `getHomRefCount`, `getHomVarCount`, `getID`, `getIndelLengths`, `getLengthOnReference`, `getLog10PError`, `getMaxPloidy`, `getMixedCount`, `getNAlleles`, `getNSamples`, `getNoCallCount`, `getPhredScaledQual`, `getReference`, `getSampleNames`, `getSampleNamesOrderedByName`, `getSource`, `getStart`, `getStructuralVariantType`, `getType`, `hasAllele`, `hasAlternateAllele`, `hasAttribute`, `hasGenotype`, `hasGenotypes`, `hasID`, `hasLog10PError`, `hasSameAllelesAs`, `hasSameAlternateAllelesAs`, `hasSymbolicAlleles`, `isBiallelic`, `isComplexIndel`, `isFiltered`, `isFullyDecoded`, `isIndel`, `isMNP`, `isMixed`, `isMonomorphicInSamples`, `isNotFiltered`, `isPointEvent`, `isPolymorphicInSamples`, `isReferenceBlock`, `isSNP`, `isSimpleDeletion`, `isSimpleIndel`, `isSimpleInsertion`, `isStructuralIndel`, `isSymbolic`, `isSymbolicOrSV`, `isVariant`, `overlaps`, `subContextFromSample`, `subContextFromSamples`, `toStringDecodeGenotypes`, `toStringWithoutGenotypes`, `validateAlternateAlleles`, `validateChromosomeCounts`, `validateRSIDs`, `validateReferenceBases`, `withinDistanceOf` |

`VCFSimpleHeaderLine` and the classes for `ALT`, `META`, `PEDIGREE` and `SAMPLE` lines
have the methods of `VCFContigHeaderLine` except `getContigIndex` and
`getSAMSequenceRecord`. `VCFHeaderVersion` has `getVersionString`, `getFormatString` and
`isAtLeastAsRecentAs`. `SAMTagAndValue` has the fields `tag` and `value`.

## Methods that are not available

A script that calls one of these is rejected at once. The methods in the last
column share their name with an available method, so the script ends when it
reaches the call. The properties that belong to these methods, such as
`header.sortOrder = x`, end the script as well.

| Class | Rejected at once | Rejected when reached |
| --- | --- | --- |
| `Cigar` | none | `add` |
| `CommonInfo` | `addFilter`, `addFilters`, `putAttribute`, `putAttributes`, `removeAttribute`, `setAttributes`, `setLog10PError`, `setName` | `clearAttributes` |
| `GenotypeLikelihoods` | `getAsMap` | none |
| `GenotypesContext` | `getUnparsedGenotypeData` | none |
| `Iso8601Date` | none | `getDate`, `getDay`, `getHours`, `getMinutes`, `getMonth`, `getSeconds`, `getTimezoneOffset`, `getYear`, `toInstant` |
| `SAMFileHeader` | `addComment`, `addProgramRecord`, `addReadGroup`, `addSequence`, `addValidationError`, `createProgramRecord`, `setComments`, `setGroupOrder`, `setProgramRecords`, `setReadGroups`, `setSequenceDictionary`, `setSortOrder`, `setTextHeader`, `setValidationErrors` | `setAttribute` |
| `SAMFileHeader.SortOrder` | `getComparator`, `getComparatorInstance` | none |
| `SAMProgramRecord` | `setCommandLine`, `setPreviousProgramGroupId`, `setProgramName`, `setProgramVersion` | `setAttribute` |
| `SAMReadGroupRecord` | `setBarcodes`, `setFlowOrder`, `setKeySequence`, `setLibrary`, `setPlatform`, `setPlatformModel`, `setPlatformUnit`, `setPredictedMedianInsertSize`, `setProgramGroup`, `setRunDate`, `setSample`, `setSequencingCenter` | `setAttribute`, `setDescription` |
| `SAMSequenceDictionary` | `addAlternativeSequenceName`, `addSequence`, `addSequenceAlias`, `setSequences` | none |
| `SAMSequenceRecord` | `addAlternativeSequenceName`, `setAlternativeSequenceName`, `setAssembly`, `setDescription`, `setMd5`, `setSequenceIndex`, `setSequenceLength`, `setSpecies` | `setAttribute` |
| `SAMValidationError` | `setRecordNumber`, `setSource` | none |
| `VCFFormatHeaderLine` | `setNumberToUnbounded`, `setSource`, `setVersion` | none |
| `VCFHeader` | `addMetaDataLine`, `getVCFRecordComparator`, `setSequenceDictionary`, `setVCFHeaderVersion`, `setWriteCommandLine`, `setWriteEngineHeaders` | none |
| `VCFInfoHeaderLine` | `setNumberToUnbounded`, `setSource`, `setVersion` | none |
| `Stream` | `collect`, `dropWhile`, `flatMap`, `flatMapToInt`, `mapMulti`, `parallel`, `spliterator`, `summaryStatistics`, `takeWhile` | none |

`SAMRecord.reverseComplement` with lists of tags, and `SAMRecord.getFileSource` for a
record that has a source, also fail when the script reaches them.
