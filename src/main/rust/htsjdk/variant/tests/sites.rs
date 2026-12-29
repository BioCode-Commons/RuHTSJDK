//! Places of variants without their records: EQH-SITE-READER.
use crate::htsjdk::samtools::util::Locatable;
use crate::htsjdk::variant::vcf::{VCFFileReader, VCFReader, VCFSiteReader};
use crate::testing::{rounds, Random};
use std::path::Path;

/// Values of a column that a record or its reader may refuse, or for which the record is needed
fn unusual(column: usize) -> &'static [&'static str] {
    match column {
        0 => &["", "#1", "2", " 1", "é"],
        1 => &[
            "",
            "x",
            "0",
            "-1",
            "1234567890",
            "9999999999",
            "+5",
            "007",
            "1 ",
        ],
        2 => &["", " "],
        3 => &["", "X", "<A>", ".", "acgt", "A*", "-"],
        4 => &[
            "", ",", "C,", "C,C", "CT,G,CT", "A", "a", "*,C", "]1:5]C", "I", "C,,G", ".",
        ],
        5 => &[
            "",
            "-1",
            "-10",
            ".5",
            "5.",
            "1.2.3",
            "1234567890123456789",
            "NaN",
            "x",
        ],
        6 => &["", "0", "PASS;q10", "q10", "pass", "q10;q10"],
        7 => &[
            "",
            "END=50",
            "END=x",
            "END",
            "XEND=5",
            "a b",
            "DP=1;END=100000",
            "END=",
        ],
        _ => &["", "GT", "GQ:GT", "XX"],
    }
}

/// Compares the places of the readers in a file with this text.
fn compare(path: &Path, text: &str) -> (usize, usize) {
    let (mut sites, mut errors) = (0, 0);
    std::fs::write(path, text).unwrap();
    let places =
        |contig: Option<&str>, start, end, kind| format!("{contig:?} {start} {end} {kind:?}");
    let mut records = VCFFileReader::withRequirement(path, false).unwrap();
    let mut found = VCFSiteReader::new(path).unwrap();
    let (records, found) = (records.iterator(), found.iterator());
    let (mut records, mut found) = match (records, found) {
        (Ok(records), Ok(found)) => (records, found),
        (records, found) => {
            // The iterator has read the first line.
            errors += 1;
            let told = [records.err(), found.err()].map(|e| e.map(|e| e.to_string()));
            assert_eq!(told[0], told[1], "{text}");
            return (sites, errors);
        }
    };
    loop {
        let record = records.next().map(|record| match record {
            Ok(r) => Ok(places(
                Some(r.getContig()),
                r.getStart(),
                r.getEnd(),
                r.getType(),
            )),
            Err(e) => Err(e.to_string()),
        });
        let site = found.next().map(|site| match site {
            Ok(s) => Ok(places(s.getContig(), s.getStart(), s.getEnd(), s.getType())),
            Err(e) => Err(e.to_string()),
        });
        assert_eq!(record, site, "{text}");
        match site {
            None => break,
            Some(Ok(_)) => sites += 1,
            Some(Err(_)) => {
                errors += 1;
                break;
            }
        }
    }
    (sites, errors)
}

#[test]
fn sites_are_those_of_the_records() {
    let mut random = Random::new(1);
    let path = std::env::temp_dir().join(format!("sites-{}.vcf", std::process::id()));
    let (mut sites, mut errors) = (0, 0);
    let mut compare = |text: &str| {
        let seen = compare(&path, text);
        (sites, errors) = (sites + seen.0, errors + seen.1);
    };
    // Each unusual value once, between two usual lines
    let start = "##fileformat=VCFv4.2\n##contig=<ID=1,length=1000000>\n\
                 #CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\n";
    for at in 0..8 {
        for value in unusual(at) {
            let usual = ["1", "100", ".", "A", "C", "50", "PASS", "DP=1"];
            let mut columns = usual;
            columns[at] = value;
            let lines = [usual, columns, usual].map(|columns| columns.join("\t"));
            compare(&(start.to_owned() + &lines.join("\n") + "\n"));
        }
    }
    for _ in 0..rounds(300) {
        let header = random.vcf_header();
        let mut text = header.lines.join("\n");
        text.push('\n');
        // Few files have wrong lines, since the first one ends the reading.
        let damage = random.pick(&[0, 0, 40, 8, 4]);
        for _ in 0..random.below(25) {
            let mut columns = random.vcf_columns(&header, true);
            if !random.one_in(4) {
                // A line for which the record is not needed
                columns[0] = "1".into();
                if columns[7].contains("END") {
                    columns[7] = "DP=1".into();
                }
                columns[3] = random.pick(&["A", "AC", "N", "ACGTT"]).into();
                columns[4] = random
                    .pick(&["C", "T", "CT", "C,G", "CT,G", "GG", "AA,T,CC"])
                    .into();
                columns[6] = random.pick(&[".", "PASS"]).into();
            }
            columns[5] = random
                .pick(&[".", "50", "0", "3.25", "007", "123456789012345678"])
                .into();
            if damage > 0 && random.one_in(damage) {
                let at = random.pick(&[0, 1, 1, 2, 3, 4, 4, 4, 5, 5, 6, 7, 7, 8]);
                let at = at.min(columns.len() - 1);
                columns[at] = random.pick(unusual(at)).into();
            }
            if damage > 0 && random.one_in(4 * damage) {
                if random.one_in(2) {
                    columns.pop();
                } else {
                    columns.push("x".into());
                }
            }
            text += &columns.join("\t");
            text += random.pick(&["\n", "\n", "\n", "\n", "\n", "\r\n"]);
            if damage > 0 && random.one_in(4 * damage) {
                text += random.pick(&["\n", "#comment\n", "##x=1\n"]);
            }
        }
        if random.one_in(4) {
            text.truncate(text.trim_end().len());
        }
        compare(&text);
    }
    std::fs::remove_file(path).unwrap();
    assert!(sites > 500 && errors > 20, "{sites} {errors}");
}
