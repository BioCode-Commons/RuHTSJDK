use ruhtsjdk::htsjdk::samtools::{
    PairInfoOrder, SamFileValidator, SamInputResource, SamReaderFactory, SamValidationHooks,
    ValidationStringency,
};
use std::fmt::Write as _;
use std::io;

fn name(index: usize) -> String {
    (0..5)
        .rev()
        .map(|bit| if index & (1 << bit) == 0 { "Aa" } else { "BB" })
        .collect()
}

fn input(order: &str) -> String {
    let mut sam = format!(
        "@HD\tVN:1.6\tSO:{order}\n@SQ\tSN:chr1\tLN:50\n@SQ\tSN:chr2\tLN:50\n@RG\tID:g\tSM:S\tPL:ILLUMINA\n"
    );
    for i in 0..32 {
        writeln!(
            sam,
            "{}\t99\tchr1\t1\t45\t5M\t=\t11\t15\tACTGT\tIIIII\tRG:Z:g\tNM:i:0",
            name(i)
        )
        .unwrap();
    }
    sam
}

fn report<H: SamValidationHooks>(
    sam: &str,
    mut validator: SamFileValidator<Vec<u8>, H>,
    limit: i32,
) -> (i32, String) {
    let mut reader = SamReaderFactory::makeDefault()
        .setValidationStringency(ValidationStringency::SILENT)
        .openResource(SamInputResource::ofInputStream(sam.as_bytes()))
        .unwrap();
    validator.setVerbose(true, limit);
    let _ = validator.validateSamFileVerbose(&mut reader, None).unwrap();
    assert!(validator.getErrorsByType().is_none());
    (
        validator.getNumErrors(),
        String::from_utf8(validator.intoInner()).unwrap(),
    )
}
#[test]
fn output_limit_retains_the_first_java_unmatched_mate() {
    let (n, text) = report(
        &input("coordinate"),
        SamFileValidator::new(Vec::new(), 2),
        1,
    );
    assert_eq!(n, 1);
    assert_eq!(
        text,
        "ERROR::MATE_NOT_FOUND:Read name AaBBAaAaBB, Mate not found for paired read\n\
         Maximum output of [1] errors reached.\n"
    );
}

#[test]
fn completed_names_can_be_reused_after_tree_removals() {
    let mut sam = input("unsorted");
    for i in 0..32 {
        writeln!(
            sam,
            "{}\t147\tchr1\t11\t45\t5M\t=\t1\t-15\tACTGT\tIIIII\tRG:Z:g\tNM:i:0",
            name(i)
        )
        .unwrap();
    }
    for (flags, pos, other, size) in [(99, 1, 11, 15), (147, 11, 1, -15)] {
        for i in [0, 1] {
            writeln!(
                sam,
                "{}\t{flags}\tchr1\t{pos}\t45\t5M\t=\t{other}\t{size}\tACTGT\tIIIII\tRG:Z:g\tNM:i:0",
                name(i)
            ).unwrap();
        }
    }
    assert_eq!(
        report(&sam, SamFileValidator::new(Vec::new(), 2), 100),
        (0, "No errors found\n".into())
    );
}

struct Hooks;
struct Reverse(Vec<String>);
impl SamValidationHooks for Hooks {
    type Order = Reverse;
    fn pairOrder(&mut self) -> Reverse {
        Reverse(Vec::new())
    }
}
impl PairInfoOrder<String> for Reverse {
    fn update(&mut self, key: &String, put: bool) -> io::Result<()> {
        if put {
            self.0.push(key.clone())
        } else {
            self.0.retain(|v| v != key)
        }
        Ok(())
    }
    fn keys(&mut self, _clear: bool) -> io::Result<Option<Vec<String>>> {
        Ok(Some(self.0.iter().rev().cloned().collect()))
    }
}
#[test]
fn provided_name_order_remains_authoritative() {
    let (n, text) = report(
        &input("unsorted"),
        SamFileValidator::newWithHooks(Vec::new(), 2, Hooks),
        1,
    );
    assert_eq!(n, 1);
    assert!(text.starts_with("ERROR::MATE_NOT_FOUND:Read name BBBBBBBBBB,"));
}

struct PartitionHooks;
#[derive(Default)]
struct ReversePartitions {
    names: Vec<String>,
    references: std::collections::BTreeSet<i32>,
}
impl SamValidationHooks for PartitionHooks {
    type Order = ReversePartitions;
    fn pairOrder(&mut self) -> Self::Order {
        ReversePartitions::default()
    }
}
impl PairInfoOrder<String> for ReversePartitions {
    fn update(&mut self, key: &String, put: bool) -> io::Result<()> {
        if put {
            self.names.push(key.clone())
        } else {
            self.names.retain(|v| v != key)
        }
        Ok(())
    }
    fn keys(&mut self, clear: bool) -> io::Result<Option<Vec<String>>> {
        let names = self.names.iter().rev().cloned().collect();
        if clear {
            self.names.clear();
        }
        Ok(Some(names))
    }

    fn updateReference(&mut self, index: i32, put: bool) -> io::Result<()> {
        if put {
            self.references.insert(index);
        } else {
            self.references.remove(&index);
        }
        Ok(())
    }

    fn references(&mut self, active: Option<i32>) -> io::Result<Option<Vec<i32>>> {
        Ok(Some(
            active
                .into_iter()
                .chain(self.references.iter().rev().copied())
                .collect(),
        ))
    }
}

#[test]
fn coordinate_order_hooks_cover_both_passes() {
    // The disk pass reverses the resident map. The final pass reverses it again.
    let (n, text) = report(
        &input("coordinate"),
        SamFileValidator::newWithHooks(Vec::new(), 2, PartitionHooks),
        1,
    );
    assert_eq!(n, 1);
    assert!(text.starts_with("ERROR::MATE_NOT_FOUND:Read name AaAaAaAaAa,"));
}

#[test]
fn custom_traversal_visits_active_reference_before_spilled_names() {
    let mut sam = input("coordinate");
    sam.push_str("last\t99\tchr2\t1\t45\t5M\t=\t11\t15\tACTGT\tIIIII\tRG:Z:g\tNM:i:0\n");
    // Reverse on spill, on reload and in the final map. The active reference ends up last.
    let (n, text) = report(
        &sam,
        SamFileValidator::newWithHooks(Vec::new(), 1, PartitionHooks),
        33,
    );
    assert_eq!(n, 33);
    let names: Vec<_> = text
        .lines()
        .filter_map(|line| {
            line.strip_prefix("ERROR::MATE_NOT_FOUND:Read name ")?
                .split_once(',')
                .map(|pair| pair.0)
        })
        .collect();
    let mut expected: Vec<_> = (0..32).rev().map(name).collect();
    expected.push("last".to_owned());
    assert_eq!(names, expected);
}

#[test]
fn default_order_of_spilled_and_resident_partitions() {
    use ruhtsjdk::htsjdk::samtools::{CoordinateSortedPairInfoMap, PairInfoCodec};
    struct Byte;
    impl PairInfoCodec<i32, ()> for Byte {
        fn encode(&mut self, out: &mut dyn io::Write, key: &i32, _: &()) -> io::Result<()> {
            out.write_all(&[*key as u8])
        }
        fn decode(&mut self, input: &mut dyn io::Read) -> io::Result<(i32, ())> {
            let mut byte = [0];
            input.read_exact(&mut byte)?;
            Ok((i32::from(byte[0]), ()))
        }
    }
    let mut map = CoordinateSortedPairInfoMap::new(2, Byte).unwrap();
    for index in [9, 17, 2, 1, 0] {
        map.put(index, index, ()).unwrap();
    }
    map.remove(2, &42).unwrap();
    let keys: Vec<_> = map
        .iterator()
        .unwrap()
        .map(|entry| entry.unwrap().0)
        .collect();
    assert_eq!(keys, [0, 17, 1, 2, 9]);
}
