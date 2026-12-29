<!-- Rules of `src/temp_file_name/`, clean-room unit 10: names of java.io.File.createTempFile. The part between the lines is the
author's model document (MODEL.md in comments). `evidence/`, `probe/` and REPORT.md belong to the evidence archive of the
project, which is not part of this repository. -->

---

# TF17-1 (Linux)

T1 = Temps no arguments (rules and private, four fresh VMs per mask). T2 = names. T3 = grid. All calls use freshly generated names. Hold only the decimal field variable in comparisons.

1. File contract and T1. Check prefix UTF-16 length >=3 before path handling. Use only the last component after trimming trailing slashes. For NIO, absent prefix becomes empty and length is unrestricted. Default suffix .tmp for files, none for directories. Use the passed directory, otherwise TMPDIR (set this to the JVM java.io.tmpdir in the caller). These choices represent overloaded methods. A null File prefix is outside the Rust signature.
2. T1/T2. Insert an unsigned decimal number without leading zero. Observed upper magnitude fits u64. Choose independent std RandomState keys per trial and hash time and retry count to produce a varying u64. Enforce File's minimum of five generated characters. This is a choice of generator, not an assertion about the JVM's probability law.
3. T1/T3. NIO keeps full components. File length adjustment for ASCII ext4 names up to length 300 on either side. For d digits, reserve 255-d characters. Trim prefix at right to fit the suffix, retaining at least three if present. If the suffix alone exceeds the remaining space by k, remove 2k characters from its end. T3 grid recheck over all successful File calls found zero deviations. Beyond tested lengths only promise the Javadoc preservation limits (first three prefix characters, dot plus three if available on a dotted suffix). For Unicode count UTF-16 units without splitting scalar values, leaving byte constraints to the OS (T1 accented string).
4. T1. Remove trailing slashes, reject remaining slash and NUL with observed class/message templates. NIO rejects a separator in the prefix as well. For ordinary filesystem errors map OS reasons to T1 strings, NIO includes path and specializes missing and denied. Linux File uses just the reason.
5. T1 and POSIX O_CREAT|O_EXCL. Atomic new file, or create directory without parents, retry collisions. Pre-mask modes 0666 File, 0600 NIO file and 0700 NIO directory yield both observed sets.

---

## What was compared with the JVM

Reference: Temurin 17.0.21.1+2, Linux x86-64, on ext4. With the number that the JVM had chosen, all 181,503 names for
prefixes and suffixes of 0 to 300 characters were equal, or the call failed with the same exception. So were 760 calls
with missing, forbidden or odd parents and arguments under two umasks, with the modes of the files. The number in the
name is random in both; only its form was compared, in 100,000 names of each side. Other file systems are not covered.
Creating 100,000 files took 5.5 s with one thread, on a machine in use.

## Provenance: the author's own statement

Copied from the author's report. Names of machines and roles neutralised.

Offline references used from knowledge of [File](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/io/File.html), [Files](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/nio/file/Files.html) and [POSIX open](https://pubs.opengroup.org/onlinepubs/9699919799/functions/open.html). No pages opened or closed.

From the common report of units 09 to 12: No product files or JDK implementation material were used.
