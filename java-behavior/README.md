# java-behavior

Results of the Java SE 17 class library that its documentation leaves open. RuHTSJDK and programs that port other Java
code use this package, so that every Java class has one model and not a copy at every place of use. It has no
dependencies and no `unsafe` code.

## Origin

The modules are written anew in a clean room. The authors had the Java API documentation, the Java Language
Specification, published papers and textbooks, and the answers of a running JVM to their own test programs. They used
neither the source code nor the class files of OpenJDK, and none of the earlier code of this project. The rules of a
module, and the observation or document behind each, are in `docs/`. The files of a module change only through its
author: whoever finds a deviation from the JVM reports it as a Java program with its output.

| Module | Java | Rules |
|---|---|---|
| `concurrent_hash_map` | `ConcurrentHashMap`: iteration order after calls one at a time | [docs/concurrent_hash_map.md](docs/concurrent_hash_map.md) |
| `math` | `Math.log10`, `log`, `pow`, `exp`, `log1p`, `expm1` | [docs/math.md](docs/math.md) |
| `sorted_collections` | `TreeMap`, `TreeSet` | [docs/sorted_collections.md](docs/sorted_collections.md) |
| `temp_file_name` | `File.createTempFile`, `Files.createTempFile`, `createTempDirectory` | [docs/temp_file_name.md](docs/temp_file_name.md) |
| `zone_names` | `Date.toString`, `TimeZone`: offsets, short names, default zone | [docs/zone_names.md](docs/zone_names.md) |
| `decimal` | `Double.toString`, `Float.toString`, `Formatter`, `DecimalFormat`, `BigDecimal` | [docs/decimal.md](docs/decimal.md) |
| `double_sum` | `DoubleStream.sum`, `average`, `Collectors.summingDouble`, `averagingDouble` | [docs/double_sum.md](docs/double_sum.md) |
| `hash_map` | `HashMap`, `HashSet`: iteration order | [docs/hash_map.md](docs/hash_map.md) |
| `object_sort` | `Arrays.sort(Object[])`, `Collections.sort`, `List.sort`: with a comparator that breaks its contract or throws | [docs/object_sort.md](docs/object_sort.md) |
| `parallel_sort` | `Arrays.parallelSort` of objects: order of equal elements | [docs/parallel_sort.md](docs/parallel_sort.md) |
| `priority_queue` | `PriorityQueue`, `PriorityBlockingQueue` | [docs/priority_queue.md](docs/priority_queue.md) |
| `regex` | `java.util.regex`: `compile`, `matches`, `lookingAt`, `find`, `replaceAll`, with groups and messages | [docs/regex.md](docs/regex.md) |
| `stream_buffering` | `BufferedInputStream`, `GZIPInputStream`, `BufferedWriter` on `OutputStreamWriter`, `Files.lines`: what reaches the stream below, and when | [docs/stream_buffering.md](docs/stream_buffering.md) |

[docs/stream_buffering.md](docs/stream_buffering.md) also has rules for streams without a class in the module; the
readers and writers that need one of them cite it.

The test programs, their raw output and the acceptance reports are kept outside of this repository. The documents
state what was compared, with the number of cases.

## Notices

`src/math/fdlibm.rs` translates two functions of fdlibm 5.3 by Sun Microsystems. Its notices stay in that file.

The tables in `src/regex/data` are made from the files of the Unicode Character Database 13.0 and from the answers of the
public methods of `java.lang.Character`. The [Unicode License](../LICENSES/Unicode-3.0.txt) applies to them.
