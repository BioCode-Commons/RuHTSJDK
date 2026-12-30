//! Readers that leave records as text or BCF bytes, and the writers that accept these. They have
//! to give the files and the errors of the ordinary readers and writers.
use super::{
    columns::{codec, Bytes},
    lines::{Header, INFO},
};
use crate::htsjdk::{
    samtools::util::{Locatable, SortingCollection, SortingCollectionCodec},
    variant::{
        variantcontext::{
            writer::{Options, VariantContextWriter, VariantContextWriterBuilder},
            Allele, GenotypeBuilder, GenotypesContext, VariantAttribute, VariantContext,
            VariantContextBuilder,
        },
        vcf::{
            BCFCopyReader, VCFCallRecord, VCFCallsReader, VCFFileReader, VCFHeader, VCFReader,
            VCFRecordCodec, VCFSelectedSamples, VCFSiteReader, VCFSiteRecord, VCFStreamReader,
            VCFStreamRecord,
        },
    },
};
use crate::testing::{rounds, Random};
use std::{
    cell::{Cell, RefCell},
    fs, io,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

/// A file for one test, which goes with it
struct TempPath(PathBuf);
impl TempPath {
    fn new(name: &str) -> Self {
        Self(std::env::temp_dir().join(format!("copies-{}-{name}", std::process::id())))
    }
}
impl Drop for TempPath {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

type Outcome = (Vec<u8>, Result<(), String>);

/// A message without the hash code by which Java tells one object from another
fn message(error: io::Error) -> String {
    let text = error.to_string();
    match text.split_once("LazyData@") {
        Some((start, rest)) => {
            let end = rest.trim_start_matches(|c: char| c.is_ascii_hexdigit());
            format!("{start}LazyData@{end}")
        }
        None => text,
    }
}

/// What a writer has written before it is closed or has failed, and the error
fn written(
    header: &VCFHeader,
    options: &[Options],
    bcf: bool,
    feed: impl FnOnce(&mut dyn VariantContextWriter) -> io::Result<()>,
) -> Outcome {
    let bytes = Bytes::default();
    let mut builder = VariantContextWriterBuilder::new();
    builder.clearOptions();
    for option in options {
        builder.setOption(*option);
    }
    if let Ok(Some(dictionary)) = header.getSequenceDictionary() {
        builder.setReferenceDictionary(dictionary);
    }
    if bcf {
        builder.setOutputBCFStream(bytes.clone());
    } else {
        builder.setOutputVCFStream(bytes.clone());
    }
    let mut writer = builder.build().unwrap();
    let result = writer
        .writeHeader(header)
        .and_then(|()| feed(&mut *writer))
        .and_then(|()| writer.close());
    drop(writer);
    let bytes = std::mem::take(&mut *bytes.0.lock().unwrap());
    (bytes, result.map_err(message))
}

fn assert_same(expected: &Outcome, found: &Outcome, what: &str) {
    if expected.0 != found.0 {
        let texts = [expected, found].map(|outcome| String::from_utf8_lossy(&outcome.0));
        let [expected, found] = texts.each_ref().map(|text| text.lines());
        let differs = expected.zip(found).find(|(a, b)| a != b);
        let lengths = texts.each_ref().map(|text| text.len());
        panic!("{what}: {lengths:?} {differs:#?}");
    }
    assert_eq!(expected.1, found.1, "{what}");
}

fn parsed(header: &Header) -> Arc<VCFHeader> {
    codec(header).1
}

/// What the lines of a file look like
#[derive(Clone, Copy, PartialEq)]
enum Form {
    Any,
    /// Valid, and nearly what the shortcuts can take
    Tidy,
    /// What stays text for each reader if the samples are in order
    Text,
}

impl Random {
    /// Fields as the header declares them, each once
    fn tidy_info(&mut self, header: &Header, form: Form) -> String {
        let mut fields: Vec<String> = Vec::new();
        let flags = form != Form::Text && self.one_in(4);
        for _ in 0..self.below(6) {
            let (name, number, kind) = self.pick(&INFO);
            let line = format!("##INFO=<ID={name},");
            let declared = header.lines.iter().any(|other| other.starts_with(&line));
            let taken = fields
                .iter()
                .any(|field| field.split('=').next() == Some(name));
            if name == "END" || !declared || taken || (kind == "Flag" && !flags) {
                continue;
            }
            fields.push(match (kind, number) {
                ("Flag", _) => name.to_owned(),
                ("Integer", _) => format!("{name}={}", self.pick(&["1", "17", "-3"])),
                ("Float", _) => format!("{name}={}", self.pick(&["0.5", "1", "2e-5"])),
                _ => format!("{name}={}", self.pick(&["x", "a|b", "17"])),
            });
        }
        if self.one_in(3) {
            fields.sort();
        }
        match fields.is_empty() {
            true => ".".to_owned(),
            false => fields.join(";"),
        }
    }

    fn plain_line(&mut self, header: &Header, form: Form) -> String {
        let bases = ["A", "C", "G", "T", "AC", "N", "ACGT"];
        let reference = self.pick(&bases);
        let alternate = match self.pick(&bases) {
            same if same == reference => "GG",
            other => other,
        };
        let mut info = self.tidy_info(header, form);
        if form == Form::Any && self.one_in(3) {
            let more = self.pick(&["DP=7", "END=50000", "DB=1", "XX=1", "S2=a,b", "S1", "H2=0"]);
            info = match &*info {
                "." => more.to_owned(),
                info => format!("{info};{more}"),
            };
        }
        let mut columns = vec![
            self.pick(&["1", "1", "chr2"]).to_owned(),
            (1 + self.below(2900)).to_string(),
            self.pick(&[".", "rs1", "a;b"]).to_owned(),
            reference.to_owned(),
            alternate.to_owned(),
            ".".to_owned(),
            self.pick(&[".", "PASS", "PASS", "PASS"]).to_owned(),
            info,
        ];
        if form != Form::Text && self.one_in(3) {
            let quality = self.pick(&["50", "3.25", "0", "123456789.12", "29.9"]);
            columns[5] = quality.to_owned();
            columns[6] = self.pick(&["PASS", "PASS", "q10"]).to_owned();
        }
        if form == Form::Any && self.one_in(8) {
            columns[6] = self.pick(&["x9", "s50;q10"]).to_owned();
        }
        if !header.samples.is_empty() {
            let rich = form != Form::Text && self.one_in(4);
            columns.push(if rich { "GT:DP:AD" } else { "GT" }.to_owned());
            for _ in &header.samples {
                let mut call = self.pick(&["0/0", "0/1", "1|1", "0|1"]).to_owned();
                if form == Form::Any && self.one_in(30) {
                    call = self.pick(&["./.", ".", "0/2", "1", "0/1:5", ""]).to_owned();
                }
                columns.push(if rich { call + ":9:4,5" } else { call });
            }
        }
        columns.join("\t")
    }

    fn vcf_text(&mut self, header: &Header, damage: bool) -> String {
        let mut text = header.lines.join("\n") + "\n";
        let form = self.pick(&[Form::Any, Form::Tidy, Form::Text]);
        for _ in 0..self.below(30) {
            let mut line = match self.below(4) {
                0 if form == Form::Any => self.vcf_columns(header, true).join("\t"),
                _ => self.plain_line(header, form),
            };
            if damage && self.one_in(12) {
                let at = self.below(line.len());
                let at = line.floor_char_boundary(at);
                match self.below(4) {
                    0 => line.truncate(at),
                    1 => line.insert(at, '\t'),
                    2 => line.insert(at, self.pick(&['é', ' ', '%', ',', ';', '=', '.', '0'])),
                    _ => line.push_str("\t0/1"),
                }
            }
            text += &line;
            text += self.pick(&["\n", "\n", "\n", "\r\n"]);
        }
        text
    }

    /// The header of a writer, often another one than that of the reader
    fn other_header(&mut self, header: &Header) -> Header {
        let mut lines = header.lines.clone();
        let mut samples = header.samples.clone();
        let columns = lines.len() - 1;
        for _ in 0..self.pick(&[0, 0, 1, 2, 6]) {
            let at = 1 + self.below(columns - 1);
            if !lines[at].starts_with("##INFO") {
                continue;
            }
            lines[at] = match self.below(4) {
                0 => lines[at].replace("Type=String", "Type=Integer"),
                1 => lines[at]
                    .replace("Number=1,Type=Integer", "Number=0,Type=Flag")
                    .replace("Number=.,Type=String", "Number=0,Type=Flag"),
                2 => format!("##x{at}=y"),
                _ => lines[at].replace("Number=0,Type=Flag", "Number=1,Type=String"),
            };
        }
        if self.one_in(6) {
            samples = self
                .pick(&[&[][..], &["z"], &["a", "b", "c", "d"]])
                .to_vec();
        }
        let mut last = "#CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO".to_owned();
        if !samples.is_empty() {
            last += "\tFORMAT\t";
            last += &samples.join("\t");
        }
        lines[columns] = last;
        // The writer does not write version 4.3.
        lines[0] = "##fileformat=VCFv4.2".to_owned();
        Header {
            lines,
            minor: 2,
            samples,
        }
    }

    fn options(&mut self) -> &'static [Options] {
        self.pick(&[
            &[Options::ALLOW_MISSING_FIELDS_IN_HEADER][..],
            &[Options::ALLOW_MISSING_FIELDS_IN_HEADER],
            &[],
            &[Options::WRITE_FULL_FORMAT_FIELD],
            &[Options::DO_NOT_WRITE_GENOTYPES],
        ])
    }
}

fn copy_records(
    path: &Path,
    writer: &mut dyn VariantContextWriter,
    change: fn(VariantContext) -> VariantContext,
) -> io::Result<()> {
    let mut reader = VCFFileReader::withRequirement(path, false)?;
    let records = reader.iterator()?;
    for record in records {
        writer.add(change(record?))?;
    }
    Ok(())
}

/// Counts the records that were written as they are and the others.
fn copy_sites(
    mut reader: VCFSiteReader,
    writer: &mut dyn VariantContextWriter,
    change: fn(VariantContext) -> VariantContext,
    counts: &mut [usize; 2],
) -> io::Result<()> {
    let records = reader.iterator()?;
    for record in records {
        let direct = match record? {
            VCFSiteRecord::Parsed(record) => {
                // A projection leaves the genotypes out of compact records only.
                writer.add(change(*record))?;
                false
            }
            VCFSiteRecord::Plain(site) => {
                let direct = writer.tryWritePlainSite(&site)?;
                if !direct {
                    writer.add(site.materialize()?)?;
                }
                direct
            }
        };
        counts[usize::from(direct)] += 1;
    }
    reader.close()
}

fn without_genotypes(record: VariantContext) -> VariantContext {
    let mut builder = VariantContextBuilder::fromVariant(&record);
    builder.noGenotypes();
    builder.make().unwrap()
}

/// All that can be seen of a record
fn seen(record: &VariantContext) -> String {
    let text = record.toStringDecodeGenotypes();
    let text = text.map_err(|e| e.to_string());
    format!(
        "{text:?} {:?} {:?} {}",
        record.info_order(),
        record.filter_order(),
        record.isFullyDecoded()
    )
}

#[test]
fn sites_that_stay_text_are_written_like_records() {
    let mut random = Random::new(5);
    let path = TempPath::new("sites.vcf");
    let (mut counts, mut bcf_counts, mut errors) = ([0; 2], [0; 2], 0);
    for _ in 0..rounds(400) {
        let header = random.vcf_header();
        let damage = random.one_in(3);
        fs::write(&path.0, random.vcf_text(&header, damage)).unwrap();
        let open = |kind| match kind {
            0 => VCFFileReader::openSites(&path.0),
            1 => VCFFileReader::openCopySitesWithRequirement(&path.0, false),
            _ => VCFFileReader::openProjectedSites(&path.0, false),
        };
        let kind = random.below(3);
        let change = if kind == 2 { without_genotypes } else { |v| v };
        // The items themselves
        let mut ordinary = VCFFileReader::withRequirement(&path.0, false).unwrap();
        let mut sites = open(kind).unwrap();
        assert_eq!(
            sites.getHeader().unwrap().toString().unwrap(),
            ordinary.getFileHeader().toString().unwrap()
        );
        let same = parsed(&random.other_header(&header));
        {
            let mut records = ordinary.iterator().ok();
            let mut sites = sites.iterator().ok();
            assert_eq!(records.is_some(), sites.is_some());
            while let (Some(records), Some(sites)) = (&mut records, &mut sites) {
                match (records.next(), sites.next()) {
                    (Some(Ok(record)), Some(Ok(site))) => {
                        assert_eq!(site.getContig(), Some(record.getContig()));
                        assert_eq!(site.getStart(), record.getStart());
                        assert_eq!(site.getEnd(), record.getEnd());
                        let site = match site {
                            VCFSiteRecord::Parsed(record) => *record,
                            VCFSiteRecord::Plain(site) => site.materialize().unwrap(),
                        };
                        assert_eq!(seen(&change(site)), seen(&change(record)));
                    }
                    (None, None) => break,
                    (record, site) => {
                        let errors = (record.unwrap().err(), site.unwrap().err());
                        let texts = (errors.0.unwrap(), errors.1.unwrap());
                        assert_eq!(texts.0.to_string(), texts.1.to_string());
                        break;
                    }
                }
            }
        }
        // The output
        let options = random.options();
        let bcf = random.one_in(4);
        let expected = written(&same, options, bcf, |writer| {
            copy_records(&path.0, writer, change)
        });
        let counts = if bcf { &mut bcf_counts } else { &mut counts };
        let found = written(&same, options, bcf, |writer| {
            copy_sites(open(kind)?, writer, change, counts)
        });
        assert_same(&expected, &found, &format!("{kind} {options:?}"));
        errors += usize::from(expected.1.is_err());
    }
    assert!(counts[0] > 200 && counts[1] > 200, "{counts:?}");
    assert!(bcf_counts[0] > 50 && bcf_counts[1] == 0, "{bcf_counts:?}");
    assert!(errors > 50, "{errors}");
}

/// Lines like those of a gVCF file
fn blocks(random: &mut Random, damage: bool) -> String {
    let mut text = String::from(
        "##fileformat=VCFv4.2\n##contig=<ID=1,length=1000000>\n\
        ##INFO=<ID=END,Number=1,Type=Integer,Description=\"x\">\n\
        ##INFO=<ID=DP,Number=1,Type=Integer,Description=\"x\">\n\
        ##INFO=<ID=KIND,Number=1,Type=String,Description=\"x\">\n\
        ##FORMAT=<ID=GT,Number=1,Type=String,Description=\"x\">\n\
        ##FORMAT=<ID=DP,Number=1,Type=Integer,Description=\"x\">\n\
        ##FORMAT=<ID=XS,Number=1,Type=String,Description=\"x\">\n\
        #CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\tFORMAT\ts\n",
    );
    let mut pos = 1;
    for _ in 0..random.below(40) {
        let end = pos + random.below(50);
        let filter = random.pick(&[".", "PASS"]);
        let mut line = if random.one_in(5) {
            format!("1\t{pos}\t.\tAC\tA,<NON_REF>\t50\t.\tDP=9;KIND=x\tGT:DP:XS\t0/1:9:y")
        } else {
            let call = random.pick(&["0/0:9", "0|0:9", "0/0", "0/0:9:z", ".:."]);
            format!("1\t{pos}\t.\tG\t<NON_REF>\t.\t{filter}\tEND={end}\tGT:DP:XS\t{call}")
        };
        if damage && random.one_in(20) {
            line = match random.below(5) {
                0 => line.replace("END=", "END=x"),
                1 => line + ":1:2",
                2 => line + "\t0/0",
                3 => line.replace("G\t<", "g\t<"),
                _ => line.replace(&format!("END={end}"), "END=0"),
            };
        }
        text += &line;
        text.push('\n');
        pos = end + 1;
    }
    text
}

#[test]
fn reference_blocks_are_written_like_records() {
    let mut random = Random::new(6);
    let path = TempPath::new("blocks.g.vcf");
    let (mut direct, mut added, mut parsed_ones, mut errors) = (0, 0, 0, 0);
    for round in 0..rounds(150) {
        let damage = random.one_in(3);
        fs::write(&path.0, blocks(&mut random, damage)).unwrap();
        let header = VCFFileReader::withRequirement(&path.0, false).unwrap();
        let mut header = header.getFileHeader().clone();
        if random.one_in(5) {
            let lines = header.getMetaDataInInputOrder();
            let samples = random.pick(&[&["t"][..], &[]]);
            let samples = samples.iter().map(|&name| name.to_owned()).collect();
            header = VCFHeader::fromMetaDataAndSamples(lines, samples).unwrap();
        }
        let options = random.options();
        // Without and with one more INFO value
        for extra in [false, true] {
            let expected = written(&header, options, false, |writer| {
                let mut reader = VCFFileReader::withRequirement(&path.0, false)?;
                for record in reader.iterator()? {
                    let record = record?;
                    let block = record.getAttribute("END").is_some();
                    let mut builder = VariantContextBuilder::fromVariant(&record);
                    if extra && block {
                        builder.attribute("KIND", "added");
                    }
                    writer.add(builder.make().unwrap())?;
                }
                Ok(())
            });
            let found = written(&header, options, false, |writer| {
                let mut reader = VCFStreamReader::openWithRequirement(&path.0, None, false)?;
                // The same records for the blocks that the writer declines
                let mut whole = VCFFileReader::withRequirement(&path.0, false)?;
                let mut whole = whole.iterator()?;
                let source = Arc::clone(reader.getHeader());
                let mut records = reader.iterator()?;
                for record in records.by_ref() {
                    let record = record?;
                    let same = whole.next().unwrap()?;
                    assert_eq!(record.getContig(), Some(same.getContig()));
                    let places = [(record.getStart(), record.getEnd())];
                    assert_eq!(places, [(same.getStart(), same.getEnd())]);
                    let taken = match extra {
                        false => writer.tryWriteReferenceBlock(&record, &source)?,
                        true => writer.tryWriteReferenceBlockWithInfo(&record, "KIND", "added")?,
                    };
                    if taken {
                        direct += 1;
                        continue;
                    }
                    let mut same = same;
                    if extra && same.getAttribute("END").is_some() {
                        let mut builder = VariantContextBuilder::fromVariant(&same);
                        builder.attribute("KIND", "added");
                        same = builder.make().unwrap();
                    }
                    match record {
                        VCFStreamRecord::Parsed(_) => parsed_ones += 1,
                        _ => added += 1,
                    }
                    writer.add(same)?;
                }
                Ok(())
            });
            assert_same(&expected, &found, &format!("{round} {extra} {options:?}"));
            errors += usize::from(expected.1.is_err());
        }
    }
    let counts = [direct, added, parsed_ones, errors];
    assert!(direct > 1000 && added > 100, "{counts:?}");
    assert!(parsed_ones > 200 && errors > 10, "{counts:?}");
}

#[test]
fn a_projection_keeps_the_errors_of_the_ordinary_reader() {
    let mut random = Random::new(7);
    let path = TempPath::new("projected.vcf");
    let (mut records, mut errors) = (0, 0);
    for _ in 0..rounds(200) {
        let header = random.vcf_header();
        let damage = random.one_in(2);
        fs::write(&path.0, random.vcf_text(&header, damage)).unwrap();
        let keep = |name: &str| matches!(name, "DP" | "AC" | "S1");
        let projected = VCFStreamReader::openProjectedVCF(&path.0, None, false, keep, &["XS"]);
        let mut projected = projected.unwrap();
        let mut ordinary = VCFFileReader::withRequirement(&path.0, false).unwrap();
        let (projected, ordinary) = (projected.iterator(), ordinary.iterator());
        let (Ok(mut projected), Ok(mut ordinary)) = (projected, ordinary) else {
            errors += 1;
            continue;
        };
        loop {
            let (record, all) = match (projected.next(), ordinary.next()) {
                (None, None) => break,
                (Some(Err(a)), Some(Err(b))) => {
                    errors += 1;
                    assert_eq!(a.to_string(), b.to_string());
                    break;
                }
                (a, b) => (a.unwrap().unwrap(), b.unwrap().unwrap()),
            };
            let VCFStreamRecord::Parsed(record) = record else {
                continue;
            };
            records += 1;
            let mut kept = all.getAttributes().clone();
            for name in all.info_order() {
                if name != "END" && !keep(name) {
                    kept.remove(name);
                }
            }
            assert_eq!(record.getAttributes(), &kept);
            let calls = [&*record, &all].map(|record| record.getGenotypes());
            match calls.map(|calls| calls.decode().map_err(|e| e.to_string())) {
                [Ok(()), Ok(())] => {}
                [a, b] => {
                    errors += 1;
                    assert_eq!(a, b);
                    continue;
                }
            }
            let [some, all] = calls.map(|calls| calls.iterator().unwrap().as_slice());
            assert_eq!(some.len(), all.len());
            for (some, all) in some.iter().zip(all) {
                assert_eq!(some.getSampleName(), all.getSampleName());
                assert_eq!(some.getAlleles(), all.getAlleles());
                let kept = all.getExtendedAttribute("XS");
                assert_eq!(some.getExtendedAttribute("XS"), kept);
                assert_eq!(
                    some.getExtendedAttributes().len(),
                    usize::from(kept.is_some())
                );
                assert!(!some.hasGQ() && !some.hasDP() && !some.hasAD() && !some.hasPL());
                assert!(!some.isPhased() && !some.isFiltered());
            }
        }
    }
    assert!(records > 500 && errors > 50, "{records} {errors}");
}

/// The calls of a line with a filter for the site and one for each genotype
fn filtered(record: &VariantContext, site: &str, calls: &str) -> VariantContext {
    let mut builder = VariantContextBuilder::fromVariant(record);
    match site {
        "PASS" => builder.passFilters(),
        name => builder.filters([name]),
    };
    if !calls.is_empty() {
        let genotypes = record.getGenotypes();
        let genotypes = genotypes.iterator().unwrap().map(|genotype| {
            let mut builder = GenotypeBuilder::fromGenotype(genotype);
            builder.filter(calls);
            builder.make().into()
        });
        builder.genotypes(GenotypesContext::fromGenotypes(genotypes.collect()));
    }
    builder.make().unwrap()
}

#[test]
fn changed_genotypes_stay_text_for_the_encoder_alone() {
    let text = "##fileformat=VCFv4.2\n##contig=<ID=1>\n\
                ##FORMAT=<ID=GT,Number=1,Type=String,Description=\"x\">\n\
                ##FORMAT=<ID=FT,Number=.,Type=String,Description=\"x\">\n\
                #CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\tFORMAT\ta\tb\n\
                1\t5\t.\tA\tC\t.\tPASS\t.\tGT\t0/1\t./.\n";
    let path = TempPath::new("changed.vcf");
    fs::write(&path.0, text).unwrap();
    let mut reader = VCFFileReader::withRequirement(&path.0, false).unwrap();
    let header = Arc::new(reader.getFileHeader().clone());
    let record = reader.iterator().unwrap().next().unwrap().unwrap();
    let expected = filtered(&record, "PASS", "low");
    let changed = || {
        let text = "GT:FT\t0/1:low\t./.:low".to_owned();
        let genotypes = record.genotypesWithText(text.into(), |genotype| {
            let mut builder = GenotypeBuilder::fromGenotype(genotype);
            builder.filter("low");
            builder.make()
        });
        let mut builder = VariantContextBuilder::fromVariant(&record);
        builder.passFilters().genotypesNoValidation(genotypes);
        builder.make().unwrap()
    };
    let found = changed();
    let write =
        |record: &VariantContext| written(&header, &[], false, |writer| writer.add(record.clone()));
    assert_same(&write(&expected), &write(&found), "text");
    assert!(found.getGenotypes().isLazyWithData());
    // A message shows decoded genotypes, unlike that for a record as it was read.
    assert_eq!(found.toString().unwrap(), expected.toString().unwrap());
    assert_eq!(seen(&changed()), seen(&expected));
    let found = changed();
    let names = |record: &VariantContext| record.getSampleNamesOrderedByName().unwrap().to_vec();
    assert_eq!(names(&found), names(&expected));
    assert!(found.getGenotypes().containsSample("b").unwrap());
}

#[test]
fn filtered_calls_are_written_like_records() {
    let mut random = Random::new(8);
    let path = TempPath::new("calls.vcf");
    let (mut direct, mut added, mut errors) = (0, 0, 0);
    for _ in 0..rounds(300) {
        let header = random.vcf_header();
        let damage = random.one_in(4);
        fs::write(&path.0, random.vcf_text(&header, damage)).unwrap();
        let output = parsed(&random.other_header(&header));
        let options = random.options();
        let site = random.pick(&["PASS", "q10", "s50"]);
        let calls = random.pick(&["", "low", "a;b"]);
        let expected = written(&output, options, false, |writer| {
            let mut reader = VCFFileReader::withRequirement(&path.0, false)?;
            for record in reader.iterator()? {
                let record = record?;
                record.getGenotypes().decode().map_err(io::Error::other)?;
                writer.add(filtered(&record, site, calls))?;
            }
            Ok(())
        });
        let found = written(&output, options, false, |writer| {
            let mut reader = VCFCallsReader::open(&path.0)?;
            for record in reader.iterator()? {
                let record = record?;
                if let VCFCallRecord::Calls(block) = &record {
                    if writer.tryWriteFilteredCalls(block, site, calls)? {
                        direct += 1;
                        continue;
                    }
                }
                added += 1;
                let alternate = match &record {
                    VCFCallRecord::Calls(block) => Some(block.hasAlternateCall()),
                    VCFCallRecord::Parsed(_) => None,
                };
                let record = record.materialize()?;
                record.getGenotypes().decode().map_err(io::Error::other)?;
                if let Some(alternate) = alternate {
                    let calls = record.getGenotypes().iterator().unwrap();
                    let mut alleles = calls.flat_map(|call| call.getAlleles());
                    assert_eq!(alternate, alleles.any(|allele| allele.isNonReference()));
                }
                writer.add(filtered(&record, site, calls))?;
            }
            Ok(())
        });
        assert_same(&expected, &found, &format!("{site} {calls} {options:?}"));
        errors += usize::from(expected.1.is_err());
    }
    assert!(
        direct > 100 && added > 500 && errors > 30,
        "{direct} {added} {errors}"
    );
}

#[test]
fn chosen_samples_of_a_line_are_those_of_a_record() {
    let mut random = Random::new(9);
    let path = TempPath::new("samples.vcf");
    let mut selected = 0;
    for _ in 0..rounds(150) {
        let header = random.vcf_header();
        fs::write(&path.0, random.vcf_text(&header, false)).unwrap();
        let names = random.pick(&[&["a"][..], &["b", "d"], &["a", "b", "c", "d"], &["a", "x"]]);
        let mut reader = VCFFileReader::openSites(&path.0).unwrap();
        let source = Arc::clone(reader.getHeader().unwrap());
        let Some(samples) = VCFSelectedSamples::new(source.clone(), names) else {
            continue;
        };
        let output = VCFHeader::fromMetaDataAndSamples(
            source.getMetaDataInInputOrder(),
            names.iter().map(|&name| name.to_owned()).collect(),
        )
        .unwrap();
        let mut ordinary = VCFFileReader::withRequirement(&path.0, false).unwrap();
        let (Ok(sites), Ok(records)) = (reader.iterator(), ordinary.iterator()) else {
            continue;
        };
        for (site, record) in sites.zip(records) {
            let (Ok(site), Ok(record)) = (site, record) else {
                break;
            };
            let VCFSiteRecord::Plain(mut site) = site else {
                continue;
            };
            if !samples.retain(&mut site) {
                continue;
            }
            selected += 1;
            let mut builder = VariantContextBuilder::fromVariant(&record);
            let calls = record.getGenotypes().subsetToSamples(names.iter().copied());
            builder.genotypesNoValidation(calls.unwrap());
            let options = &[Options::ALLOW_MISSING_FIELDS_IN_HEADER];
            let expected = written(&output, options, false, |writer| {
                writer.add(builder.make().unwrap())
            });
            let found = written(&output, options, false, |writer| {
                assert!(writer.tryWritePlainSite(&site)?);
                Ok(())
            });
            assert_same(&expected, &found, &format!("{names:?}"));
        }
    }
    assert!(selected > 100, "{selected}");
}

#[test]
fn a_snp_is_written_like_a_record() {
    let mut random = Random::new(10);
    let (mut direct, mut declined) = (0, 0);
    for _ in 0..rounds(400) {
        let source = random.vcf_header();
        let header = parsed(&random.other_header(&source));
        let options = random.options();
        let bcf = random.one_in(8);
        let contig = random.pick(&["1", "chr2"]);
        let position = random.pick(&[1, 77, 2999]);
        let [a, b] = [0, 1].map(|_| random.pick(b"ACGTACGTN"));
        let mut info = Vec::new();
        for (name, text) in [
            ("DP", false),
            ("END", false),
            ("S1", true),
            ("Z_9", false),
            ("a", true),
        ] {
            if random.one_in(if name == "END" || name == "a" { 12 } else { 2 }) {
                info.push(match text != random.one_in(20) {
                    true => (name, VariantAttribute::String("x1".into())),
                    false => (name, VariantAttribute::Integer(random.pick(&[-7, 0, 123]))),
                });
            }
        }
        let taken = std::cell::Cell::new(false);
        let found = written(&header, options, bcf, |writer| {
            taken.set(writer.tryWriteUnfilteredSnp(contig, position, a, b, &info)?);
            Ok(())
        });
        if !taken.get() {
            declined += 1;
            let nothing = written(&header, options, bcf, |_| Ok(()));
            assert_same(&nothing, &found, "declined");
            continue;
        }
        direct += 1;
        let mut builder = VariantContextBuilder::new();
        builder
            .chr(contig)
            .start(position.into())
            .stop(position.into());
        builder.alleles([
            Allele::createByte(a, true).unwrap(),
            Allele::createByte(b, false).unwrap(),
        ]);
        for (name, value) in &info {
            builder.attribute(*name, value.clone());
        }
        let expected = written(&header, options, bcf, |writer| {
            writer.add(builder.make().unwrap())
        });
        assert_same(&expected, &found, &format!("{info:?} {options:?}"));
    }
    assert!(direct > 50 && declined > 50, "{direct} {declined}");
}

/// Sites in both forms
#[derive(Clone)]
struct SiteCodec(VCFRecordCodec);
impl SortingCollectionCodec<VCFSiteRecord> for SiteCodec {
    fn setInputStream(&mut self, stream: &mut dyn io::Read) -> io::Result<()> {
        self.0.setInputStream(stream)
    }
    fn encode(&mut self, site: &VCFSiteRecord, stream: &mut dyn io::Write) -> io::Result<()> {
        self.0.encodeSiteRecord(site, stream)
    }
    fn decode(&mut self, stream: &mut dyn io::Read) -> io::Result<Option<VCFSiteRecord>> {
        self.0.decodeSiteRecord(stream).map_err(io::Error::other)
    }
}

/// A sort by position as text and as records, with the header of the output for the runs
#[test]
fn sorted_sites_are_written_like_sorted_records() {
    let mut random = Random::new(11);
    let path = TempPath::new("sorted.vcf");
    let (mut counts, mut errors, mut replayed) = ([0; 2], 0, 0);
    for round in 0..rounds(300) {
        let header = random.vcf_header();
        fs::write(&path.0, random.vcf_text(&header, false)).unwrap();
        let mut output = random.other_header(&header);
        if random.one_in(2) {
            output.lines[1..header.lines.len()].clone_from_slice(&header.lines[1..]);
            output.samples.clone_from(&header.samples);
        }
        let output = parsed(&output);
        let missing = random.one_in(2);
        let options = random.options();
        let limit = random.pick(&[2, 5, 100]);
        let codec = VCFRecordCodec::withMissingFields(output.clone(), missing).unwrap();
        let ordered = random.one_in(3);
        fn order(ordered: bool, a: &dyn Locatable, b: &dyn Locatable) -> i32 {
            match ordered {
                // All runs are in order already.
                true => 0,
                false => a.getStart().cmp(&b.getStart()) as i32,
            }
        }
        let expected = written(&output, options, false, |writer| {
            let compare = |a: &VariantContext, b: &VariantContext| order(ordered, a, b);
            let mut rows = SortingCollection::newInstance(codec.clone(), compare, limit).unwrap();
            let mut reader = VCFFileReader::withRequirement(&path.0, false)?;
            for record in reader.iterator()? {
                rows.add(record?).map_err(io::Error::other)?;
            }
            rows.doneAdding().map_err(io::Error::other)?;
            for record in rows.iterator().map_err(io::Error::other)? {
                writer.add(record.map_err(io::Error::other)?)?;
            }
            Ok(())
        });
        let found = written(&output, options, false, |writer| {
            let compare = |a: &VCFSiteRecord, b: &VCFSiteRecord| order(ordered, a, b);
            let codec = SiteCodec(codec.clone());
            let mut rows = SortingCollection::newInstance(codec, compare, limit).unwrap();
            let mut reader = VCFFileReader::openSites(&path.0)?;
            let mut total = 0;
            for record in reader.iterator()? {
                let record = record?;
                total += 1;
                rows.add(record).map_err(io::Error::other)?;
            }
            rows.doneAdding().map_err(io::Error::other)?;
            // The runs do not say what the encoder has let pass.
            let checked = missing == options.contains(&Options::ALLOW_MISSING_FIELDS_IN_HEADER);
            if ordered && checked && total > limit {
                // Runs of `limit` records and the rest
                let mut left = total;
                let done = rows.try_replay_ordered_runs(
                    |codec| codec.0.encodedOnlyPlainSites().then_some(()),
                    |(), _, run| {
                        let count = left.min(limit);
                        left -= count;
                        writer.tryWriteOrderedRun(&output, run, count as usize)
                    },
                )?;
                if done {
                    replayed += 1;
                    return Ok(());
                }
            }
            for record in rows.iterator().map_err(io::Error::other)? {
                match record.map_err(io::Error::other)? {
                    VCFSiteRecord::Parsed(record) => {
                        counts[0] += 1;
                        writer.add(*record)?;
                    }
                    VCFSiteRecord::Plain(site) => {
                        counts[1] += 1;
                        if !writer.tryWritePlainSite(&site)? {
                            writer.add(site.materialize()?)?;
                        }
                    }
                }
            }
            Ok(())
        });
        let what = format!("{round} {options:?} {missing} {ordered} {limit}");
        assert_same(&expected, &found, &what);
        errors += usize::from(expected.1.is_err());
    }
    assert!(counts[0] > 200 && counts[1] > 200, "{counts:?}");
    assert!(errors > 30 && replayed > 0, "{errors} {replayed}");
}

#[test]
fn a_plain_site_with_calls_cannot_be_replayed_under_a_sites_only_header() {
    let path = TempPath::new("calls-run.vcf");
    let input = "##fileformat=VCFv4.2\n\
                 ##FORMAT=<ID=GT,Number=1,Type=String,Description=\"x\">\n\
                 #CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\tFORMAT\ta\n\
                 1\t1\t.\tA\tT\t.\t.\t.\tGT\t0/0\n";
    fs::write(&path.0, input).unwrap();
    let mut reader = VCFFileReader::openSites(&path.0).unwrap();
    let site = reader.iterator().unwrap().next().unwrap().unwrap();
    assert!(matches!(site, VCFSiteRecord::Plain(_)));
    let mut codec = VCFRecordCodec::withMissingFields(VCFHeader::new(), true).unwrap();
    let mut run = Vec::new();
    codec.encodeSiteRecord(&site, &mut run).unwrap();
    assert!(!codec.encodedOnlyPlainSites());
    let error = codec.decodeSiteRecord(&mut &run[..]).err().unwrap();
    assert!(error.to_string().contains("whitespace in the INFO field"));
}

/// The files of a writer with an index and a digest
fn files_of(
    output: &Path,
    header: &VCFHeader,
    options: &[Options],
    feed: impl FnOnce(&mut dyn VariantContextWriter) -> io::Result<()>,
) -> Vec<Outcome> {
    let mut builder = VariantContextWriterBuilder::new();
    builder.clearOptions().setOption(Options::INDEX_ON_THE_FLY);
    for option in options {
        builder.setOption(*option);
    }
    builder.setReferenceDictionary(header.getSequenceDictionary().unwrap());
    builder.setOutputFile(output).unwrap().setCreateMD5(true);
    let mut writer = builder.build().unwrap();
    let result = writer
        .writeHeader(header)
        .and_then(|()| feed(&mut *writer))
        .and_then(|()| writer.close());
    drop(writer);
    let result = result.map_err(message);
    let name = output.to_str().unwrap();
    ["", ".idx", ".tbi", ".md5"]
        .map(|end| {
            let path = format!("{name}{end}");
            let mut bytes = fs::read(&path).unwrap_or_default();
            if end == ".idx" {
                // The time of the file follows its name and size.
                if let Some(at) = bytes.iter().skip(12).position(|&b| b == 0) {
                    bytes[12 + at + 9..][..8].fill(0);
                }
            }
            let _ = fs::remove_file(path);
            (bytes, result.clone())
        })
        .into()
}

/// The records that BCF can hold
fn as_bcf(vcf: &Path) -> Vec<u8> {
    let mut reader = VCFFileReader::withRequirement(vcf, false).unwrap();
    let header = reader.getFileHeader().clone();
    let options = &[Options::ALLOW_MISSING_FIELDS_IN_HEADER];
    let records = reader.iterator();
    let mut records: Vec<_> = records
        .into_iter()
        .flatten()
        .map_while(Result::ok)
        .collect();
    records.retain(|record| {
        written(&header, options, true, |w| w.add(record.clone()))
            .1
            .is_ok()
    });
    let (bytes, result) = written(&header, options, true, |writer| {
        records
            .into_iter()
            .try_for_each(|record| writer.add(record))
    });
    result.unwrap();
    bytes
}

#[test]
fn copied_files_are_those_of_a_loop_over_the_records() {
    let mut random = Random::new(12);
    let inputs = [TempPath::new("in.vcf"), TempPath::new("in.bcf")];
    let outputs = ["out.vcf", "out.vcf.gz", "out.bcf"].map(TempPath::new);
    let (mut good, mut bad) = ([[0; 3]; 2], 0);
    // The records from each input that the copy to BCF has not built
    let encoded = [Cell::new(0), Cell::new(0)];
    for round in 0..rounds(600) {
        let mut header = random.vcf_header();
        // The writers have no version 4.3.
        header.minor = header.minor.min(2);
        header.lines[0] = format!("##fileformat=VCFv4.{}", header.minor);
        if round % 4 < 2 {
            // The order in which the writers put them. Records are copied to BCF only then.
            header.lines[1..].sort();
        }
        let mut text = random.vcf_text(&header, false);
        if round % 4 == 1 && !header.samples.is_empty() {
            // Plain records, among which a few of the others stand
            for position in 1..40 {
                let bases = random.pick(&["A\tC", "G\tT", "AT\tA"]);
                text += &format!("chr2\t{}\t.\t{bases}\t.\tPASS\t.\tGT", 1000 + position);
                for _ in &header.samples {
                    text += random.pick(&["\t0/1", "\t0/0", "\t1/1", "\t./."]);
                }
                text += "\n";
            }
        }
        fs::write(&inputs[0].0, text).unwrap();
        let from = random.below(2);
        if from == 1 {
            let mut bytes = as_bcf(&inputs[0].0);
            if random.one_in(3) {
                let start = 9 + bytes.windows(2).position(|pair| pair == b"\n\0").unwrap();
                for _ in 0..random.below(3) {
                    if start < bytes.len() {
                        let at = start + random.below(bytes.len() - start);
                        bytes[at] = random.pick(&[0, 1, 0x11, 0x17, 0x7f, 0x80, 0xff, b',']);
                    }
                }
                if random.one_in(3) {
                    bytes.truncate(start.max(random.below(bytes.len())));
                }
            }
            fs::write(&inputs[1].0, bytes).unwrap();
        } else if random.one_in(4) {
            fs::write(&inputs[0].0, random.vcf_text(&header, true)).unwrap();
        } else if random.one_in(2) {
            // The text of records that BCF can hold too
            fs::write(&inputs[1].0, as_bcf(&inputs[0].0)).unwrap();
            let reader = VCFFileReader::withRequirement(&inputs[0].0, false).unwrap();
            let options = &[Options::ALLOW_MISSING_FIELDS_IN_HEADER];
            let (text, result) = written(reader.getFileHeader(), options, false, |writer| {
                copy_records(&inputs[1].0, writer, |v| v)
            });
            if result.is_ok() {
                fs::write(&inputs[0].0, text).unwrap();
            }
        }
        let input = &inputs[from].0;
        let output = match VCFFileReader::withRequirement(input, false) {
            Ok(reader) if !random.one_in(4) => Arc::new(reader.getFileHeader().clone()),
            Ok(_) => parsed(&random.other_header(&header)),
            // Damage in the header
            Err(error) => {
                let other = BCFCopyReader::open(input, false).err().unwrap();
                assert_eq!(error.to_string(), other.to_string());
                continue;
            }
        };
        let options = random.options();
        let to = random.below(3);
        let what = format!("{round} {from} {to} {options:?}");
        let run = |feed: &dyn Fn(&mut dyn VariantContextWriter) -> io::Result<()>| {
            if round % 2 == 0 {
                files_of(&outputs[to].0, &output, options, feed)
            } else {
                vec![written(&output, options, to == 2, feed)]
            }
        };
        let places = [(); 2].map(|_| Rc::new(RefCell::new(Vec::new())));
        let expected = run(&|writer| {
            for record in VCFFileReader::withRequirement(input, false)?.iterator()? {
                let record = record?;
                let place = (record.getContig().to_owned(), record.getStart());
                writer.add(record)?;
                places[0].borrow_mut().push(place);
            }
            Ok(())
        });
        let found = run(&|writer| {
            let places = Rc::clone(&places[1]);
            let reader = BCFCopyReader::open(input, false)?;
            writer.copyBCF(reader.afterEach(move |contig, start| {
                places.borrow_mut().push((contig.to_owned(), start));
            }))
        });
        assert_eq!(places[0], places[1], "{what}");
        for (expected, found) in expected.iter().zip(&found) {
            assert_same(expected, found, &what);
        }
        match expected[0].1.is_ok() {
            true => good[from][to] += 1,
            false => bad += 1,
        }
        if to == 2 {
            // The result is that of above; this only counts.
            let _ = written(&output, options, true, |writer| {
                BCFCopyReader::open(input, false)?.copy(writer, Some(&output), |_, _| {
                    encoded[from].set(encoded[from].get() + 1);
                    Ok(())
                })
            });
        }
    }
    assert!(good.as_flattened().iter().all(|&n| n > 20), "{good:?}");
    assert!(bad > 50, "{bad}");
    assert!(encoded.iter().all(|n| n.get() > 100), "{encoded:?}");
}

#[test]
fn records_of_bcf_that_stay_bytes_are_the_records_of_the_file() {
    fn accept(_: &VCFHeader, line: &str) -> bool {
        line.contains("\tPASS\t")
    }
    let mut random = Random::new(13);
    let paths = [TempPath::new("bytes.vcf"), TempPath::new("bytes.bcf")];
    let (mut counts, mut again) = ([0; 2], [0; 2]);
    for round in 0..rounds(300) {
        let header = random.vcf_header();
        fs::write(&paths[0].0, random.vcf_text(&header, false)).unwrap();
        let bytes = as_bcf(&paths[0].0);
        let path = &paths[1].0;
        fs::write(path, bytes).unwrap();
        let open = |selected: bool| match selected {
            true => VCFFileReader::openSelectedBinarySites(path, false, accept),
            false => VCFFileReader::openCopySitesWithRequirement(path, false),
        };
        let own = VCFFileReader::withRequirement(path, false).unwrap();
        let output = match random.one_in(3) {
            true => parsed(&random.other_header(&header)),
            false => Arc::new(own.getFileHeader().clone()),
        };
        let options = random.options();
        for selected in [false, true] {
            let what = format!("{round} {selected} {options:?}");
            let expected = written(&output, options, false, |writer| {
                copy_records(path, writer, |v| v)
            });
            let found = written(&output, options, false, |writer| {
                copy_sites(open(selected)?, writer, |v| v, &mut counts)
            });
            assert_same(&expected, &found, &what);
            // The bytes give the record, also when the reader is gone.
            // Include the exception class as well as its message.
            let failure = |error: io::Error| format!("{error:?}");
            let mut reader = open(selected).unwrap();
            let sites = reader.iterator().map(|rows| rows.collect::<Vec<_>>());
            drop(reader);
            let mut records = VCFFileReader::withRequirement(path, false).unwrap();
            let (sites, mut records) = match (sites, records.iterator()) {
                (Ok(sites), Ok(records)) => (sites, records),
                (sites, records) => {
                    assert_eq!(
                        sites.err().map(failure),
                        records.err().map(failure),
                        "{what}"
                    );
                    continue;
                }
            };
            for site in sites {
                let record = records
                    .next()
                    .unwrap_or_else(|| panic!("extra site: {what}"));
                let (site, record) = match (site, record) {
                    (Ok(site), Ok(record)) => (site, record),
                    (site, record) => {
                        assert_eq!(site.err().map(failure), record.err().map(failure), "{what}");
                        continue;
                    }
                };
                let plain = matches!(site, VCFSiteRecord::Plain(_));
                again[usize::from(plain)] += 1;
                let site = match site {
                    VCFSiteRecord::Parsed(record) => *record,
                    VCFSiteRecord::Plain(site) => {
                        assert!(!selected || accept(&output, site.text()));
                        site.materialize().unwrap()
                    }
                };
                assert_eq!(seen(&site), seen(&record), "{what}");
            }
            assert!(records.next().is_none(), "missing site: {what}");
        }
    }
    assert!(counts[0] > 200 && counts[1] > 100, "{counts:?}");
    assert!(again[0] > 200 && again[1] > 100, "{again:?}");
}

/// A FORMAT column that the caller has checked, with the filters of the site
#[test]
fn calls_checked_by_the_caller_are_written_like_records() {
    let mut random = Random::new(15);
    let path = TempPath::new("checked.vcf");
    let (mut direct, mut added) = (0, 0);
    for round in 0..rounds(200) {
        let mut text = String::from(
            "##fileformat=VCFv4.2\n##FILTER=<ID=q10,Description=\"x\">\n\
            ##FILTER=<ID=s50,Description=\"x\">\n\
            ##INFO=<ID=DP,Number=1,Type=Integer,Description=\"x\">\n\
            ##FORMAT=<ID=GT,Number=1,Type=String,Description=\"x\">\n\
            ##FORMAT=<ID=DP,Number=1,Type=Integer,Description=\"x\">\n\
            ##FORMAT=<ID=FT,Number=.,Type=String,Description=\"x\">\n\
            #CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\tFORMAT\ta\tb\n",
        );
        for position in 1..random.below(20) {
            let info = random.pick(&[".", ".", ".", "DP=9"]);
            text += &format!("1\t{position}\t.\tA\tC\t.\tPASS\t{info}\tGT:DP");
            for _ in 0..2 {
                let call = random.pick(&["0/0", "0/1", "1|0"]);
                let depth = random.pick(&["7", "0", "12", "31", "."]);
                text += &format!("\t{call}:{depth}");
            }
            text += "\n";
        }
        fs::write(&path.0, text).unwrap();
        let site = random.pick(&["PASS", "q10", "q10;s50"]);
        let output = VCFFileReader::withRequirement(&path.0, false).unwrap();
        let output = output.getFileHeader();
        let options = random.options();
        let change = |record: VariantContext| {
            record.getGenotypes().decode().unwrap();
            let mut builder = VariantContextBuilder::fromVariant(&record);
            match site {
                "PASS" => builder.passFilters(),
                names => builder.filters(names.split(';')),
            };
            builder.make().unwrap()
        };
        let expected = written(output, options, false, |writer| {
            let mut reader = VCFFileReader::withRequirement(&path.0, false)?;
            for record in reader.iterator()? {
                writer.add(change(record?))?;
            }
            Ok(())
        });
        let found = written(output, options, false, |writer| {
            // A missing depth would go from the end of a sample.
            let project = move |_: &VCFHeader, calls: &str| {
                let alternate = calls.contains("0/1") || calls.contains("1|0");
                (!calls.contains('.')).then(|| (calls.to_owned(), site, alternate))
            };
            let mut reader = VCFCallsReader::openWithCheckedCalls(&path.0, project)?;
            for record in reader.iterator()? {
                let record = record?;
                if let VCFCallRecord::Calls(block) = &record {
                    // Neither another filter nor one for the genotypes fits to the checked text.
                    assert!(!writer.tryWriteFilteredCalls(block, "s50", "")?);
                    assert!(!writer.tryWriteFilteredCalls(block, site, "low")?);
                    assert!(!writer.tryWriteFilteredCalls(block, site, "PASS")?);
                    if writer.tryWriteFilteredCalls(block, site, "")? {
                        direct += 1;
                        continue;
                    }
                }
                added += 1;
                writer.add(change(record.materialize()?))?;
            }
            Ok(())
        });
        assert_same(&expected, &found, &format!("{round} {site} {options:?}"));
    }
    assert!(direct > 100 && added > 100, "{direct} {added}");
}

/// `GenotypeBuilder.filter` takes PASS for no filter, so FT is not written for it.
#[test]
fn passing_genotypes_are_left_to_the_record() {
    let path = TempPath::new("passing.vcf");
    let text = "##fileformat=VCFv4.2\n\
        ##FORMAT=<ID=GT,Number=1,Type=String,Description=\"x\">\n\
        ##FORMAT=<ID=FT,Number=.,Type=String,Description=\"x\">\n\
        #CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\tFORMAT\ta\n\
        1\t5\t.\tA\tC\t.\tPASS\t.\tGT\t0/1\n";
    fs::write(&path.0, text).unwrap();
    let mut reader = VCFCallsReader::open(&path.0).unwrap();
    let output = VCFFileReader::withRequirement(&path.0, false).unwrap();
    let mut random = Random::new(1);
    let mut blocks = 0;
    for record in reader.iterator().unwrap() {
        let VCFCallRecord::Calls(block) = record.unwrap() else {
            continue;
        };
        blocks += 1;
        let (_, result) = written(output.getFileHeader(), random.options(), false, |writer| {
            assert!(!writer.tryWriteFilteredCalls(&block, "PASS", "PASS")?);
            assert!(writer.tryWriteFilteredCalls(&block, "PASS", "low")?);
            Ok(())
        });
        result.unwrap();
    }
    assert_eq!(blocks, 1);
}

/// Each `tryWrite` with an index and a digest, also where the index refuses the place
#[test]
fn an_index_gets_the_places_of_records_that_stay_text() {
    let mut random = Random::new(16);
    let input = TempPath::new("indexed-in.vcf");
    let outputs = ["indexed.vcf", "indexed.vcf.gz"].map(TempPath::new);
    let (mut good, mut bad) = ([[0; 5]; 2], [[0; 5]; 2]);
    for round in 0..rounds(400) {
        let (kind, to) = (round % 5, random.below(2));
        let mut text = String::from(
            "##fileformat=VCFv4.2\n##contig=<ID=1,length=1000000>\n\
            ##contig=<ID=2,length=1000000>\n##FILTER=<ID=q10,Description=\"x\">\n\
            ##INFO=<ID=DP,Number=1,Type=Integer,Description=\"x\">\n\
            ##INFO=<ID=END,Number=1,Type=Integer,Description=\"x\">\n\
            ##INFO=<ID=KIND,Number=1,Type=String,Description=\"x\">\n\
            ##FORMAT=<ID=GT,Number=1,Type=String,Description=\"x\">\n\
            ##FORMAT=<ID=FT,Number=.,Type=String,Description=\"x\">\n\
            #CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\tFORMAT\ts\n",
        );
        let (mut contig, mut position) = (1, 1);
        for _ in 0..1 + random.below(60) {
            position += random.below(9000);
            if random.one_in(60) {
                contig = 3 - contig;
                position = 1;
            } else if random.one_in(200) {
                position = 1 + position / 2;
            }
            text += &match kind {
                0 | 3 => format!("{contig}\t{position}\t.\tACG\tA\t.\tPASS\tDP=4\tGT\t0/1\n"),
                4 => format!("{contig}\t{position}\t.\tA\tC\t.\t.\tDP=4\tGT\t./.\n"),
                _ => {
                    let end = position + random.below(3000);
                    format!("{contig}\t{position}\t.\tA\t<NON_REF>\t.\t.\tEND={end}\tGT\t0/0\n")
                }
            };
        }
        fs::write(&input.0, text).unwrap();
        let output = VCFFileReader::withRequirement(&input.0, false).unwrap();
        let output = output.getFileHeader();
        let expected = files_of(&outputs[to].0, output, &[], |writer| {
            let mut reader = VCFFileReader::withRequirement(&input.0, false)?;
            for record in reader.iterator()? {
                let record = record?;
                let mut builder = match kind {
                    // The record of a SNP has no source.
                    4 => VariantContextBuilder::new(),
                    _ => VariantContextBuilder::fromVariant(&record),
                };
                writer.add(match kind {
                    2 => builder.attribute("KIND", "added").make().unwrap(),
                    3 => {
                        record.getGenotypes().decode().map_err(io::Error::other)?;
                        filtered(&record, "q10", "low")
                    }
                    4 => {
                        let start = record.getStart().into();
                        builder.chr(record.getContig()).start(start).stop(start);
                        builder.alleles(record.getAlleles().to_vec());
                        builder.attribute("DP", VariantAttribute::Integer(4));
                        builder.make().unwrap()
                    }
                    _ => record,
                })?;
            }
            Ok(())
        });
        let found = files_of(&outputs[to].0, output, &[], |writer| {
            match kind {
                0 => {
                    for site in VCFFileReader::openSites(&input.0)?.iterator()? {
                        let VCFSiteRecord::Plain(site) = site? else {
                            panic!("a site that is no text");
                        };
                        assert!(writer.tryWritePlainSite(&site)?);
                    }
                }
                1 | 2 => {
                    let mut reader = VCFStreamReader::openWithRequirement(&input.0, None, false)?;
                    let source = Arc::clone(reader.getHeader());
                    for block in reader.iterator()? {
                        let block = block?;
                        assert!(match kind {
                            1 => writer.tryWriteReferenceBlock(&block, &source)?,
                            _ => writer.tryWriteReferenceBlockWithInfo(&block, "KIND", "added")?,
                        });
                    }
                }
                3 => {
                    for calls in VCFCallsReader::open(&input.0)?.iterator()? {
                        let VCFCallRecord::Calls(calls) = calls? else {
                            panic!("calls that are no text");
                        };
                        assert!(writer.tryWriteFilteredCalls(&calls, "q10", "low")?);
                    }
                }
                _ => {
                    let mut reader = VCFFileReader::withRequirement(&input.0, false)?;
                    for record in reader.iterator()? {
                        let record = record?;
                        let info = [("DP", VariantAttribute::Integer(4))];
                        let (contig, start) = (record.getContig(), record.getStart());
                        assert!(writer.tryWriteUnfilteredSnp(contig, start, b'A', b'C', &info)?);
                    }
                }
            }
            Ok(())
        });
        for (expected, found) in expected.iter().zip(&found) {
            assert_same(expected, found, &format!("{round} {kind} {to}"));
        }
        match expected[0].1.is_ok() {
            true => good[to][kind] += 1,
            false => bad[to][kind] += 1,
        }
    }
    assert!(good.as_flattened().iter().all(|&n| n > 5), "{good:?}");
    // Only a tabix index checks the order.
    assert!(bad[1].iter().all(|&n| n > 2), "{bad:?}");
}

/// An output that fails after some bytes
struct Full(usize);
impl io::Write for Full {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(data.len())
            .ok_or_else(|| io::Error::other("full"))?;
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_copy_that_fails_names_the_same_record() {
    let mut random = Random::new(14);
    let paths = [TempPath::new("full.vcf"), TempPath::new("full.bcf")];
    let (mut compared, mut named) = (0, 0);
    for _ in 0..rounds(150) {
        let mut header = random.vcf_header();
        header.minor = 2;
        header.lines[0] = "##fileformat=VCFv4.2".into();
        fs::write(&paths[0].0, random.vcf_text(&header, false)).unwrap();
        let bytes = as_bcf(&paths[0].0);
        let start = bytes.windows(2).position(|pair| pair == b"\n\0").unwrap() + 2;
        if start == bytes.len() {
            continue;
        }
        let room = start + random.below(bytes.len() - start);
        fs::write(&paths[1].0, &bytes).unwrap();
        let from = &paths[random.below(2)].0;
        let output = VCFFileReader::withRequirement(from, false).unwrap();
        let bcf = random.one_in(2);
        let run = |feed: &dyn Fn(&mut dyn VariantContextWriter) -> io::Result<()>| {
            let mut builder = VariantContextWriterBuilder::new();
            builder.clearOptions();
            let dictionary = output.getFileHeader().getSequenceDictionary().unwrap();
            builder.setReferenceDictionary(dictionary);
            match bcf {
                true => builder.setOutputBCFStream(Full(room)),
                false => builder.setOutputVCFStream(Full(room)),
            };
            let mut writer = builder.build().unwrap();
            writer.writeHeader(output.getFileHeader())?;
            feed(&mut *writer)
        };
        let expected = run(&|writer| copy_records(from, writer, |v| v));
        let found = run(&|writer| writer.copyBCF(BCFCopyReader::open(from, false)?));
        let texts = [expected, found].map(|result| result.map_err(message));
        assert_eq!(texts[0], texts[1]);
        compared += 1;
        named += usize::from(texts[0].as_ref().is_err_and(|text| text.contains("[VC ")));
    }
    assert!(compared > 50 && named > 20, "{compared} {named}");
}

#[test]
fn what_a_dropped_writer_leaves_in_its_file() {
    let path = TempPath::new("dropped.vcf");
    let header = VCFHeader::new();
    let mut lengths = Vec::new();
    for discard in [None, Some(true), Some(false)] {
        let mut builder = VariantContextWriterBuilder::new();
        builder.clearOptions().setOutputFile(&path.0).unwrap();
        if let Some(discard) = discard {
            builder.setDiscardUnflushedOnDrop(discard);
        }
        let mut writer = builder.build().unwrap();
        writer.writeHeader(&header).unwrap();
        drop(writer);
        lengths.push(fs::metadata(&path.0).unwrap().len());
    }
    assert!(lengths[2] > 0);
    assert_eq!(lengths, [0, 0, lengths[2]]);
}

#[test]
fn failed_bcf_leaves_the_prefix_through_each_split_length() {
    let input = TempPath::new("lengths.vcf");
    let output = TempPath::new("lengths.bcf");
    let text = "##fileformat=VCFv4.2\n##contig=<ID=chr1,length=500000>\n\
        #CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\n";
    // The second record has no contig in the dictionary.
    fs::write(
        &input.0,
        format!("{text}chr1\t1\t.\tA\tG\t.\tPASS\t.\nchr2\t2\t.\tA\tG\t.\tPASS\t.\n"),
    )
    .unwrap();
    let reader = VCFFileReader::withRequirement(&input.0, false).unwrap();
    let header = reader.getFileHeader();
    // BCF 2.1 header including NUL, then HTSJDK's 32-byte site and no samples.
    let mut prefix = b"BCF\x02\x01".to_vec();
    prefix.extend((text.len() as i32 + 1).to_le_bytes());
    prefix.extend(text.as_bytes());
    prefix.push(0);
    let start = prefix.len();
    prefix.extend(32_i32.to_le_bytes());
    prefix.extend(0_i32.to_le_bytes());
    for offset in [1, 2, 3, 5, 6, 7] {
        let size = start + offset;
        let mut builder = VariantContextWriterBuilder::new();
        builder
            .clearOptions()
            .setBuffer(size as i32)
            .setOutputFile(&output.0)
            .unwrap();
        let mut writer = builder.build().unwrap();
        writer.writeHeader(header).unwrap();
        let error = copy_records(&input.0, &mut *writer, |v| v).unwrap_err();
        assert!(error.to_string().contains("java.util.Map.get"), "{error}");
        drop(writer);
        assert_eq!(
            fs::read(&output.0).unwrap(),
            prefix[..size],
            "offset {offset}"
        );
    }
}
