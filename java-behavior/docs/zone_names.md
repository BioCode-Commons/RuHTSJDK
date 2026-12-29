<!-- Rules of `src/zone_names/`, clean-room unit 11: display names of time zones. The part between the lines is the
author's model document (MODEL.md in comments). `evidence/`, `probe/` and REPORT.md belong to the evidence archive of the
project, which is not part of this repository. -->

---

# TZ17-1

1. Z1, Zones table. Treat the sorted available ids as exact spellings. Use the two US SHORT labels verbatim. Store the pair (offset in milliseconds, daylight) at 1900-01-01 UTC and every observed change until 2101-01-01 exclusive. The probe samples every day, then bisects differing intervals to the first differing millisecond. Packed values are twice the signed offset plus a 0/1 daylight bit. Select the last row at or before the query. Hypothesis of at most one change per day is checked by Z4 random instants. No extrapolation outside the table period.
2. Z2, Zones custom and TimeZone custom ID grammar. For signed GMT parse hours or hours and minutes (optional colon, two minute digits), max 23 and 59. Normalize to two digits per field and retain the zero sign. Both labels are the normalized name. No seasonal adjustment. Generate the ASCII spelling arithmetically. Unknowns have no entry. Date text falls back to GMT (Z2 junk).
3. Z3, Zones env, evidence/defaults. Prefer a nonempty user setting, then nonempty TZ (strip an initial colon and posix/), then supplied system zone. With neither known use the reference host's Etc/UTC. Match known names and normalized customs as above. Unknown plain TZ gives GMT. Unknown setting with known underlying TZ produced a signed GMT offset consistent with the current date in that zone (New York, Paris, Kolkata), zero as GMT. In this fallback only, GMT+01:30 as TZ yielded a reversed sign and posix/Europe/Paris yielded GMT. Use the system clock for this fallback only, expose a deterministic function with an explicit timestamp too. No general POSIX parser.
4. Z2 and Date.toString contract. Apply total offset before splitting into days and seconds with floor division. Count Gregorian years from 1970 and months from January, using the Gregorian 4/100/400 rule. Day zero is Thursday. Print English three-letter names, zero-padded day and clock to whole seconds, appropriate short label, and year. Z4, Zones check, uses an independent JVM run to test this rule and Z1.

For Z4 use the seed and two counts in the gzip stream and the recurrence in Zones.draw. Strings are length-prefixed ASCII (writeUTF). Rebuild by replacing crate/data.tsv with the output from Z1 and recompiling.

---

## What was compared with the JVM

Reference: Temurin 17.0.21.1+2 with its own time zone data, Linux x86-64, English names. The table has the 632 identifiers
of `TimeZone.getAvailableIDs()`, their two short names, and offset and daylight flag from 1900 to 2100. The answers for
63,200,000 random instants, for the second before, at and after each of 69,175 changes, and for all names agreed.

The choice of the default zone was observed for 48 settings of `TZ` and `user.timezone` on one machine whose own zone is
Etc/UTC. Two changes within one day which cancel each other could have been missed. Instants outside of 1900 to 2100 have
no answer here.

## Provenance: the author's own statement

Copied from the author's report. Names of machines and roles neutralised.

Public references used offline from knowledge of [Date](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/util/Date.html), [TimeZone](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/util/TimeZone.html) and [GregorianCalendar](https://docs.oracle.com/en/java/javase/17/docs/api/java.base/java/util/GregorianCalendar.html). All labels and transitions came from public method results. No pages opened or closed.

From the common report of units 09 to 12: No product files or JDK implementation material were used.
