use ruhtsjdk::htsjdk::samtools::{
    PairInfoOrder, SAMRecord, SAMTagValue, SamFileValidator, SamInputResource, SamReaderFactory,
    SamValidationHooks, ValidationStringency,
};
use std::{collections::BTreeSet, io};

const HEADER: &str = "@HD\tVN:1.6\tSO:unsorted\n@SQ\tSN:c\tLN:20\n@RG\tID:g\tSM:s\tPL:ILLUMINA\n";
const READ: &str = "a\t4\t*\t0\t0\t*\t*\t0\t0\tA\tI\tRG:Z:g";

#[derive(Default)]
struct Hooks {
    names: Vec<String>,
    invalid: bool,
}
impl SamValidationHooks for &mut Hooks {
    type Order = Reverse;
    fn pairOrder(&mut self) -> Reverse {
        Reverse {
            invalid: self.invalid,
            ..Reverse::default()
        }
    }
    fn startRecords(&mut self) -> io::Result<()> {
        self.names.push("start".into());
        Ok(())
    }
    fn progress(&mut self, r: &SAMRecord) -> io::Result<()> {
        self.names.push(r.getReadName().unwrap().into());
        Ok(())
    }
    fn versionList(&mut self) -> io::Result<String> {
        Ok("host versions".into())
    }
    fn attributeText(&mut self, value: &SAMTagValue) -> io::Result<Option<String>> {
        assert_eq!(value, &SAMTagValue::Float(0.5));
        Ok(Some("host float".into()))
    }
}

#[derive(Default)]
struct Reverse {
    names: BTreeSet<String>,
    refs: BTreeSet<i32>,
    invalid: bool,
}
impl PairInfoOrder<String> for Reverse {
    fn update(&mut self, name: &String, put: bool) -> io::Result<()> {
        if put {
            self.names.insert(name.clone());
        } else {
            self.names.remove(name);
        }
        Ok(())
    }
    fn keys(&mut self, clear: bool) -> io::Result<Option<Vec<String>>> {
        let mut names: Vec<_> = self.names.iter().rev().cloned().collect();
        if clear {
            self.names.clear();
        }
        if self.invalid {
            names.fill("x".into());
        }
        Ok(Some(names))
    }
    fn updateReference(&mut self, index: i32, put: bool) -> io::Result<()> {
        if put {
            self.refs.insert(index);
        } else {
            self.refs.remove(&index);
        }
        Ok(())
    }
    fn references(&mut self, active: Option<i32>) -> io::Result<Option<Vec<i32>>> {
        let mut all = self.refs.clone();
        all.extend(active);
        Ok(Some(all.into_iter().rev().collect()))
    }
}

fn validate(sam: &str, hooks: &mut Hooks, verbose: bool, limit: i32) -> Result<String, String> {
    let mut reader = SamReaderFactory::makeDefault()
        .setValidationStringency(ValidationStringency::SILENT)
        .openResource(SamInputResource::ofInputStream(sam.as_bytes()))
        .unwrap();
    let mut validator = SamFileValidator::newWithHooks(Vec::new(), 1, hooks);
    validator.setVerbose(verbose, limit);
    let result = if verbose {
        validator.validateSamFileVerbose(&mut reader, None)
    } else {
        validator.validateSamFileSummary(&mut reader, None)
    };
    assert!(!result.map_err(|e| e.to_string())?);
    Ok(String::from_utf8(validator.intoInner()).unwrap())
}

#[test]
fn progress_stops_before_limit_and_summary_visits_all() {
    let sam = format!("{HEADER}{READ}\nb\t4\t*\t0\t0\t*\t*\t0\t0\tC\tI\n{READ}\n");
    let mut h = Hooks::default();
    assert!(validate(&sam, &mut h, true, 1)
        .unwrap()
        .contains("Maximum output"));
    assert_eq!(h.names, ["start", "a"]);
    h.names.clear();
    validate(&sam, &mut h, false, 1).unwrap();
    assert_eq!(h.names, ["start", "a", "b", "a"]);
}

#[test]
fn diagnostic_text_is_overridable() {
    let sam = format!("{}{READ}\tCG:f:0.5\n", HEADER.replace("1.6", "9.9"));
    let out = validate(&sam, &mut Hooks::default(), true, 10).unwrap();
    assert!(out.contains("acceptable versions: host versions"));
    assert!(out.contains("containing the value: host float"));
}

#[test]
fn order_covers_spills_and_rejects_bad_permutations() {
    for order in ["unsorted", "coordinate"] {
        let mut sam = HEADER.replace("unsorted", order) + "@SQ\tSN:d\tLN:20\n";
        for (name, chrom, mate) in [
            ("a", "c", "c"),
            ("b", "c", "d"),
            ("z", "c", "d"),
            ("z", "d", "c"),
            ("x", "d", "d"),
        ] {
            let flag = if name == "z" && chrom == "d" { 129 } else { 65 };
            sam += &format!(
                "{name}\t{flag}\t{chrom}\t1\t60\t1M\t{mate}\t1\t0\tA\tI\tRG:Z:g\tNM:i:0\n"
            );
        }
        let mut h = Hooks::default();
        let out = validate(&sam, &mut h, true, 100).unwrap();
        let names: Vec<_> = out
            .lines()
            .map(|l| {
                l.split("Read name ")
                    .nth(1)
                    .unwrap()
                    .split(',')
                    .next()
                    .unwrap()
            })
            .collect();
        assert_eq!(names, ["x", "b", "a"]);
        h.invalid = true;
        assert!(validate(&sam, &mut h, true, 100).is_err());
    }
}
