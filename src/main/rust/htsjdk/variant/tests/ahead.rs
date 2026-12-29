//! Ordered VCF scans, including records kept beyond their reader.
use crate::htsjdk::{
    samtools::util::{
        parallelism::{in_job, Ordered},
        BlockCompressedOutputStream,
    },
    tribble::{
        index::{Index, IndexFactory},
        FeatureCodec,
    },
    variant::{
        variantcontext::VariantContext,
        vcf::{VCFCodec, VCFFileReader, VCFHeader, VCFHeaderVersion, VCFReader},
    },
};
use std::{fmt::Write as _, fs, io::Write as _, path::Path};

fn records() -> String {
    let mut text = String::from(
        "##fileformat=VCFv4.2\n##contig=<ID=1,length=5000>\n\
        ##FORMAT=<ID=GT,Number=1,Type=String,Description=\"Call\">\n\
        #CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\tFORMAT\ts\n",
    );
    for pos in 1..=4000 {
        let call = if pos == 1777 { "0/1:extra" } else { "0/1" };
        writeln!(
            text,
            "1\t{pos}\tid{pos}\tA\tC\t50\tPASS\tX=one,two;DP={pos};Y=longer;Z=more\tGT\t{call}"
        )
        .unwrap();
    }
    text
}

fn trace(path: &Path, ahead: bool) -> Vec<String> {
    let mut reader = VCFFileReader::withRequirement(path, false).unwrap();
    let rows = if ahead {
        reader.streamingIterator()
    } else {
        reader.iterator()
    }
    .unwrap();
    let mut seen = Vec::new();
    for row in rows {
        let record = match row {
            Ok(record) => record,
            Err(error) => {
                seen.push(error.to_string());
                break;
            }
        };
        let calls = record.getGenotypes();
        assert!(calls.isLazyWithData());
        let text = calls.getUnparsedGenotypeData::<String>().unwrap();
        if let Err(error) = calls.decode() {
            assert_eq!(record.getStart(), 1777);
            assert!(calls.isLazyWithData());
            assert_eq!(error.to_string(), calls.decode().unwrap_err().to_string());
            seen.push(error.to_string());
        } else {
            assert!(!calls.isLazyWithData());
            assert!(calls.getUnparsedGenotypeData::<String>().is_none());
            seen.push(format!("{text} {}", record.toString().unwrap()));
        }
    }
    seen
}

#[test]
fn deferred_genotype_and_record_errors_keep_their_positions() {
    let path = std::env::temp_dir().join(format!("ahead-errors-{}.vcf", std::process::id()));
    let mut text = records();
    text = text.replace("1\t1650\t", "#ignored\r\n1\t1650\t");
    text = text.replace("1\t3200\t", "1\tbad\t");
    fs::write(&path, text).unwrap();
    let expected = trace(&path, false);
    assert_eq!(expected.len(), 3199);
    assert_eq!(trace(&path, true), expected);
    fs::remove_file(path).unwrap();
}

#[test]
fn two_scans_query_early_drop_and_pool_reader() {
    let path = std::env::temp_dir().join(format!("ahead-scans-{}.vcf.gz", std::process::id()));
    let mut bytes = Vec::new();
    {
        let mut out = BlockCompressedOutputStream::new(&mut bytes, None).unwrap();
        out.write_all(records().as_bytes()).unwrap();
        out.close().unwrap();
    }
    fs::write(&path, bytes).unwrap();
    let index = IndexFactory::createTabixIndex(&path, &mut VCFCodec::new(), None).unwrap();
    index.writeBasedOnFeaturePath(&path).unwrap();
    let mut left = VCFFileReader::new(&path).unwrap();
    let mut right = VCFFileReader::new(&path).unwrap();
    let mut a = left.streamingIterator().unwrap();
    let mut b = right.streamingIterator().unwrap();
    for pos in 1..=250 {
        assert_eq!(a.next().unwrap().unwrap().getStart(), pos);
        assert_eq!(b.next().unwrap().unwrap().getStart(), pos);
    }
    let kept = a.next().unwrap().unwrap();
    drop(a);
    drop(left);
    let mut jobs = Ordered::new();
    let other = path.clone();
    jobs.submit(move || {
        assert!(in_job());
        let mut reader = VCFFileReader::new(other).unwrap();
        let mut query = reader.query("1", 300, 600).unwrap();
        assert_eq!(query.next().unwrap().unwrap().getStart(), 300);
        drop(query);
        let rows = reader.streamingIterator().unwrap();
        rows.map(|row| row.unwrap().getStart()).last()
    });
    assert_eq!(jobs.take(), Some(Some(4000)));
    assert_eq!(b.next().unwrap().unwrap().getStart(), 251);
    b.close();
    drop(b);
    assert_eq!(
        right
            .query("1", 120, 120)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .getStart(),
        120
    );
    assert_eq!(kept.getStart(), 251);
    kept.getGenotypes().decode().unwrap();
    fs::remove_file(path.with_extension("gz.tbi")).unwrap();
    fs::remove_file(path).unwrap();
}

/// A codec that knows the header of [`records`].
fn codec() -> VCFCodec {
    let mut codec = VCFCodec::new();
    let header: Vec<_> = records()
        .lines()
        .skip(1)
        .take(3)
        .map(str::to_owned)
        .collect();
    codec
        .parseHeaderFromLines(&header, VCFHeaderVersion::VCF4_2)
        .unwrap();
    codec
}

/// A clone of a codec shares its header. The genotypes of a record belong to the header at the
/// time when they are first asked for, whether or not a job has decoded them before.
#[test]
fn a_header_set_by_a_clone_counts_for_genotypes_decoded_ahead() {
    let mut codec = codec();
    let mut clone = (*codec).clone();
    let text = records();
    let sample = |record: &VariantContext| {
        let calls = record.getGenotypes();
        assert!(calls.isLazyWithData());
        calls.decode().unwrap();
        let names = calls.getSampleNamesOrderedByName().unwrap();
        assert_eq!(calls.get(0).unwrap().getSampleName(), names[0].as_deref());
        names[0].clone().unwrap()
    };
    let mut rows = text.lines().skip(4);
    for line in rows.by_ref().take(200) {
        assert_eq!(sample(&codec.decode(line).unwrap().unwrap()), "s");
    }
    let rest = rows.map(|line| format!("{line}\n")).collect::<String>();
    let mut pieces = rest.as_bytes().chunks(8192);
    let mut more = |bytes: &mut Vec<u8>| {
        let piece = pieces.next();
        bytes.extend_from_slice(piece.unwrap_or_default());
        Ok(piece.is_some())
    };
    let mut ahead = codec.recordsAhead(false).unwrap();
    let mut name = "s";
    let mut kept = Vec::new();
    for pos in 201..=1700 {
        // Within a batch, whose other records are decoded already.
        if [300, 301, 1000].contains(&pos) {
            name = if pos == 301 { "s" } else { "other" };
            let header = VCFHeader::fromMetaDataAndSamples([], vec![name.into()]).unwrap();
            let version = VCFHeaderVersion::VCF4_2;
            clone.setVCFHeader(header, version).unwrap();
        }
        let record = ahead.next(&mut more, &|error, _| error);
        let record = record.unwrap().unwrap().unwrap();
        assert_eq!(record.getStart(), pos);
        if pos % 7 == 0 {
            kept.push(record);
        } else {
            assert_eq!(sample(&record), name, "{pos}");
        }
    }
    assert!(kept.iter().all(|record| sample(record) == "other"));
}

#[test]
fn partial_split_keeps_the_other_fields_for_lazy_errors() {
    let mut codec = codec();
    let kept = codec
        .decode("1\t1\t.\tA\tC\t50\tPASS\t.\tGT\t0/1:extra")
        .unwrap()
        .unwrap();
    codec.decode("1\t2\t.\tA\tC\t50\tPASS\t.\tGT\t1/1").unwrap();
    assert!(codec.decode("1\t321\tshort").is_err());
    let error = kept.getGenotypes().decode().unwrap_err().to_string();
    assert!(error.contains("keys = GT\t1/1, values = 321"), "{error}");
}
