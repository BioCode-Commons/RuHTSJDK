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
    let mut sam=format!("@HD\tVN:1.6\tSO:{order}\n@SQ\tSN:chr1\tLN:50\n@SQ\tSN:chr2\tLN:50\n@RG\tID:g\tSM:S\tPL:ILLUMINA\n");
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
    assert_eq!(text,"ERROR::MATE_NOT_FOUND:Read name AaBBAaAaBB, Mate not found for paired read\nMaximum output of [1] errors reached.\n");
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
            writeln!(sam,"{}\t{flags}\tchr1\t{pos}\t45\t5M\t=\t{other}\t{size}\tACTGT\tIIIII\tRG:Z:g\tNM:i:0",name(i)).unwrap();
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
