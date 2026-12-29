//! Random VCF headers and lines.
use crate::testing::Random;

/// The names of INFO lines with their Number and Type.
pub(super) const INFO: [(&str, &str, &str); 24] = [
    ("DP", "1", "Integer"),
    ("AC", "A", "Integer"),
    ("AF", "A", "Float"),
    ("XF", ".", "Float"),
    ("DB", "0", "Flag"),
    ("H2", "0", "Flag"),
    ("S1", "1", "String"),
    ("S2", "2", "String"),
    ("SN", ".", "String"),
    ("SR", "R", "String"),
    ("SG", "G", "String"),
    ("C1", "1", "Character"),
    ("CN", ".", "Character"),
    // HTSJDK sets the Number of a flag to 0.
    ("N0", "1", "Flag"),
    ("END", "1", "Integer"),
    ("PL", ".", "String"),
    ("FT", ".", "String"),
    // Names with the same hash code in Java, and one that is the start of another
    ("AaBB", ".", "String"),
    ("BBAa", ".", "String"),
    ("AaAa", ".", "Integer"),
    ("BBBB", "1", "String"),
    ("D", "1", "String"),
    ("a", ".", "String"),
    ("Z_9", "1", "Integer"),
];
pub(super) const FILTERS: [&str; 3] = ["q10", "s50", "LowQual"];

pub(super) struct Header {
    /// With the line of the columns
    pub lines: Vec<String>,
    pub minor: usize,
    pub samples: Vec<&'static str>,
}

impl Random {
    pub(super) fn vcf_header(&mut self) -> Header {
        let minor = self.pick(&[1, 2, 2, 3, 3]);
        let mut lines = vec![format!("##fileformat=VCFv4.{minor}")];
        for (name, number, kind) in INFO {
            // Some fields are not declared.
            if self.one_in(12) {
                continue;
            }
            lines.push(format!(
                "##INFO=<ID={name},Number={number},Type={kind},Description=\"x\">"
            ));
        }
        for filter in FILTERS {
            lines.push(format!("##FILTER=<ID={filter},Description=\"x\">"));
        }
        for (name, number, kind) in [
            ("GT", "1", "String"),
            ("GQ", "1", "Integer"),
            ("DP", "1", "Integer"),
            ("AD", "R", "Integer"),
            ("PL", "G", "Integer"),
            ("FT", ".", "String"),
            ("HQ", "2", "Integer"),
            ("XS", ".", "String"),
            ("XD", "1", "Float"),
        ] {
            // A FORMAT line hides the INFO line with the same name.
            if self.one_in(if name == "PL" { 3 } else { 15 }) {
                continue;
            }
            lines.push(format!(
                "##FORMAT=<ID={name},Number={number},Type={kind},Description=\"x\">"
            ));
        }
        for (contig, length) in [
            ("1", 1_000_000),
            ("chr2", 2_000_000_000),
            ("HLA-A*01:01", 3000),
        ] {
            lines.push(format!("##contig=<ID={contig},length={length}>"));
        }
        let samples = match self.below(5) {
            0 => vec![],
            1 => vec!["s"],
            2 => vec!["b", "a", "c"],
            _ => vec!["a", "b", "c", "d"],
        };
        let mut columns = "#CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO".to_owned();
        if !samples.is_empty() {
            columns += "\tFORMAT\t";
            columns += &samples.join("\t");
        }
        lines.push(columns);
        Header {
            lines,
            minor,
            samples,
        }
    }

    fn info_value(&mut self) -> String {
        const VALUES: [&str; 26] = [
            "",
            "0",
            "1",
            "17",
            "-3",
            "2147483648",
            "0.5",
            "1e-5",
            "nan",
            "true",
            "x",
            "é",
            "日本",
            ".",
            "%2C",
            "%30",
            "%",
            "%zz",
            "%3B%3D",
            "a=b",
            "text",
            "00",
            "1,",
            ",",
            "A",
            "\u{1F9EC}",
        ];
        let count = match self.below(8) {
            0..=3 => 1,
            4 | 5 => 2,
            6 => 3,
            _ => self.below(6),
        };
        let values: Vec<_> = (0..count).map(|_| self.pick(&VALUES)).collect();
        values.join(",")
    }
    pub(super) fn info_name(&mut self) -> &'static str {
        match self.below(20) {
            0 => self.pick(&["", "XX", "é", "DPX", "P", "%41"]),
            _ => INFO[self.below(INFO.len())].0,
        }
    }
    /// An INFO column. `strict` columns have the declared types and seldom an error.
    pub(super) fn info(&mut self, strict: bool) -> String {
        let wide = self.one_in(12);
        let most = if wide { 90 } else { 7 };
        let mut fields = self.many(most, |random| {
            if strict {
                return random.typed_field();
            }
            if random.one_in(if wide { 2 } else { 6 }) {
                // More names than a small map holds
                return format!("K{}={}", random.below(80), random.info_value());
            }
            let name = random.info_name();
            match random.below(7) {
                0 => name.to_owned(),
                1 => format!("{name}={}", random.pick(&["0", "", "1"])),
                _ => format!("{name}={}", random.info_value()),
            }
        });
        if !strict && self.one_in(40) {
            fields.push(self.pick(&["a b", "a\tb", "c= "]).to_owned());
        }
        if fields.is_empty() {
            return if strict || !self.one_in(10) { "." } else { "" }.to_owned();
        }
        fields.join(";")
    }
    fn typed_field(&mut self) -> String {
        let (name, number, kind) = self.pick(&INFO);
        let count = match number {
            "0" => 0,
            "1" => 1,
            "2" => 2,
            _ => 1 + self.below(3),
        };
        let values: Vec<_> = (0..count)
            .map(|_| match (kind, self.below(12)) {
                (_, 0) => ".",
                ("Integer", _) => self.pick(&["1", "0", "-5", "2000000000"]),
                ("Float", _) => self.pick(&["0.5", "1", "1e-9", "0"]),
                ("Character", _) => self.pick(&["A", "é", "0"]),
                _ => self.pick(&["abc", "0", "x y".trim_end_matches(" y"), "é"]),
            })
            .collect();
        if values.is_empty() {
            return name.to_owned();
        }
        format!("{name}={}", values.join(","))
    }

    fn genotype(&mut self, alleles: usize, format: &[&str]) -> String {
        let mut text = Vec::new();
        for &field in format {
            let one = |random: &mut Self| random.pick(&["0", "7", "35", "99", "12345"]).to_owned();
            let missing = self.one_in(6);
            text.push(match field {
                "GT" => {
                    let ploidy = self.pick(&[2, 2, 2, 2, 1, 3]);
                    let calls: Vec<_> = (0..ploidy)
                        .map(|_| match self.below(alleles + 1) {
                            n if n == alleles => ".".to_owned(),
                            n => n.to_string(),
                        })
                        .collect();
                    calls.join(self.pick(&["/", "/", "|"]))
                }
                _ if missing => ".".to_owned(),
                "FT" => self.pick(&["PASS", "q10", "q10;s50", "x"]).to_owned(),
                "AD" => vec![one(self); alleles].join(","),
                "PL" => vec![one(self); alleles * (alleles + 1) / 2].join(","),
                "HQ" => self.pick(&["1,2", ".,.", "1,.", "5"]).to_owned(),
                "XS" => self.pick(&["abc", "a,b", ",", "", ".,.,.", "é"]).to_owned(),
                "XD" => self.pick(&["0.25", "1"]).to_owned(),
                _ => one(self),
            });
        }
        // Fields at the end may be left out.
        if self.one_in(3) {
            text.truncate(1 + self.below(text.len()));
        }
        text.join(":")
    }

    /// The columns of a line that is mostly valid.
    pub(super) fn vcf_columns(&mut self, header: &Header, strict: bool) -> Vec<String> {
        let alts: &[&str] = &[
            "C",
            "G",
            "T",
            "A",
            "CT",
            "ACGT",
            "C,G",
            "CT,G",
            "<DEL>",
            "*",
            ".",
            "C,<NON_REF>",
            "N",
            "c",
            "TTTTTTTT,T",
        ];
        let reference = self.pick(&["A", "A", "A", "AC", "ACGTT", "a", "N"]);
        let mut columns: Vec<String> = vec![
            self.pick(&["1", "1", "1", "chr2", "HLA-A*01:01"]).into(),
            self.pick(&["1", "100", "100", "2999", "999999"]).into(),
            self.pick(&[".", ".", "rs1", "a;b"]).into(),
            reference.into(),
            self.pick(alts).into(),
            self.pick(&[
                ".",
                "50",
                "0",
                "3.25",
                "1000000000",
                "29.999",
                "1e3",
                "0.001",
            ])
            .into(),
            self.pick(&[".", "PASS", "PASS", "q10", "s50;q10", "LowQual;q10;s50"])
                .into(),
            self.info(strict),
        ];
        if !header.samples.is_empty() {
            let alleles = match &*columns[4] {
                "." => 1,
                text => 1 + text.split(',').count(),
            };
            let mut format = vec!["GT"];
            for field in ["GQ", "DP", "AD", "PL", "FT", "HQ", "XS", "XD"] {
                if self.one_in(3) {
                    format.push(field);
                }
            }
            if format.len() > 1 && self.one_in(10) {
                format.remove(0);
            }
            columns.push(format.join(":"));
            for _ in &header.samples {
                columns.push(self.genotype(alleles, &format));
            }
        }
        columns
    }
}
