//! Copy and concatenate BAM files at BGZF block boundaries. When a header
//! shares a block with records, only that block needs to be recompressed.
#![allow(non_snake_case)]

use super::{
    util::{
        file_uri, BinaryCodec, BlockCompressedFilePointerUtil as Pointer,
        BlockCompressedInputStream as Input, BlockCompressedOutputStream as Output,
        BlockCompressedStreamConstants as Constants, FileExtensions, FileTermination, Log,
        Md5CalculatingOutputStream, RuntimeIOException,
    },
    BAMFileReader, BAMFileWriter, SAMException, SAMFileHeader, SAMUtils, SortOrder,
    StreamInflatingIndexingOutputStream as Indexed, ValidationStringency,
};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

pub struct BamFileIoUtils;

fn append(path: &Path, suffix: &str) -> PathBuf {
    let mut result = path.as_os_str().to_owned();
    result.push(suffix);
    result.into()
}
fn sam(message: String) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        SAMException::withMessage(message),
    )
}

fn diagnostic(path: &Path, error: io::Error) {
    // A closed diagnostic stream must not turn a sidecar failure into a panic.
    let _ = writeln!(
        io::stderr(),
        "BamIndexingThread ({}): {error}",
        path.display()
    );
}

impl BamFileIoUtils {
    #[deprecated(note = "Use FileExtensions::BAM")]
    pub const BAM_FILE_EXTENSION: &'static str = FileExtensions::BAM;
    pub fn isBamFile(file: Option<&Path>) -> bool {
        file.and_then(Path::file_name)
            .is_some_and(|name| name.to_string_lossy().ends_with(FileExtensions::BAM))
    }
    pub fn reheaderBamFile(
        header: &SAMFileHeader,
        input: impl AsRef<Path>,
        output: impl AsRef<Path>,
    ) -> io::Result<()> {
        Self::reheaderBamFileWithOptions(header, input, output, true, true)
    }
    pub fn reheaderBamFileWithOptions(
        header: &SAMFileHeader,
        input: impl AsRef<Path>,
        output: impl AsRef<Path>,
        createMd5: bool,
        createIndex: bool,
    ) -> io::Result<()> {
        Self::reheaderBamFileReporting(header, input, output, createMd5, createIndex, diagnostic)
    }
    /// Like reheaderBamFileWithOptions, with a handler for index creation
    /// failures or cancellation (BrokenPipe) instead of the default stderr.
    /// If both outputs fail, the handler receives the worker failure and
    /// the caller receives the primary error.
    fn reheaderBamFileReporting(
        header: &SAMFileHeader,
        input: impl AsRef<Path>,
        output: impl AsRef<Path>,
        createMd5: bool,
        createIndex: bool,
        report: impl FnOnce(&Path, io::Error),
    ) -> io::Result<()> {
        let input = input.as_ref();
        let output = output.as_ref();
        // Upstream checks both permissions on the original input path.
        Self::check_permissions(input)?;
        Input::assertNonDefectivePath(input)?;
        let mut compressed = Input::fromFile(input)?;
        let original = BAMFileReader::readHeader(
            &mut BinaryCodec::fromInputStream(&mut compressed),
            ValidationStringency::DEFAULT_STRINGENCY,
            Some(&input.to_string_lossy()),
        )
        .map_err(io::Error::other)?;
        compressed.close()?;
        let sort = header.getSortOrder();
        if sort != SortOrder::unsorted && sort != original.getSortOrder() {
            return Err(sam(format!(
                "Sort order of new header does not match the original file, needs to be {}",
                original.getSortOrder()
            )));
        }
        let index = createIndex.then(|| append(output, FileExtensions::BAI_INDEX));
        Self::with_output(output, createMd5, index.as_deref(), report, |out| {
            BAMFileWriter::writeHeader(&mut *out, header).map_err(io::Error::other)?;
            Self::blockCopyBamFile(input, out, true, false)
        })
        .map(|_| ())
    }
    fn check_permissions(path: &Path) -> io::Result<()> {
        if !path.exists() {
            return Err(sam(format!(
                "Cannot read non-existent file: {}",
                file_uri(path)?
            )));
        }
        if path.is_dir() {
            return Err(sam(format!(
                "Cannot read file because it is a directory: {}",
                file_uri(path)?
            )));
        }
        if File::open(path).is_err() {
            return Err(sam(format!(
                "File exists but is not readable: {}",
                file_uri(path)?
            )));
        }
        if OpenOptions::new().write(true).open(path).is_err() {
            return Err(sam(format!(
                "File exists but is not writable: {}",
                std::path::absolute(path)?.display()
            )));
        }
        Ok(())
    }
    /// Leave the destination open. Only skip a terminator if its complete
    /// canonical BGZF member is present.
    pub fn blockCopyBamFile(
        input: impl AsRef<Path>,
        mut output: impl Write,
        skipHeader: bool,
        skipTerminator: bool,
    ) -> io::Result<()> {
        let path = input.as_ref();
        let mut file = File::open(path)?;
        let termination = Input::checkTerminationChannel(&mut file)?;
        if termination == FileTermination::DEFECTIVE {
            return Err(sam(format!(
                "{} does not have a valid GZIP block at the end of the file.",
                file_uri(path)?
            )));
        }
        let mut position = 0u64;
        if skipHeader {
            let pointer = SAMUtils::findVirtualOffsetOfFirstRecordInBamPath(path)
                .map_err(io::Error::other)?;
            let mut block = Input::fromFile(path)?;
            block.seek(pointer)?;
            let remaining = block.available()? as u64;
            {
                let mut encoded = Output::new(&mut output, None)?;
                Self::transfer(&mut block, &mut encoded, remaining)?;
                encoded.flush()?;
            }
            position = Pointer::getBlockAddress(block.getFilePointer()) as u64;
            block.close()?;
            file.seek(SeekFrom::Start(position))?;
        }
        let skip = if skipTerminator && termination == FileTermination::HAS_TERMINATOR_BLOCK {
            Constants::EMPTY_GZIP_BLOCK.len() as u64
        } else {
            0
        };
        let count = file
            .metadata()?
            .len()
            .saturating_sub(skip)
            .saturating_sub(position);
        Self::transfer(&mut file, &mut output, count)
    }
    fn transfer(input: impl Read, mut output: impl Write, count: u64) -> io::Result<()> {
        // IOUtil.transferByStream uses the same chunk size as the pipe.
        // The primary stream sees each chunk before its index consumer.
        let mut input = input.take(count);
        let capacity = (super::Defaults::NON_ZERO_BUFFER_SIZE as u64).min(count);
        let mut bytes = vec![0u8; capacity as usize];
        while input.limit() != 0 {
            let n = input.read(&mut bytes)?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Truncated BAM block",
                ));
            }
            output.write_all(&bytes[..n])?;
        }
        Ok(())
    }
    /// Keep the first header, omit all input terminators, then append one
    /// canonical terminator. The gathered index uses basename.bai while
    /// reheaderBamFile writes output.bam.bai.
    pub fn gatherWithBlockCopying(
        bams: impl IntoIterator<Item = impl AsRef<Path>>,
        output: impl AsRef<Path>,
        createIndex: bool,
        createMd5: bool,
    ) -> io::Result<()> {
        Self::gatherWithBlockCopyingReporting(bams, output, createIndex, createMd5, diagnostic)
    }
    /// As for reheaderBamFileReporting. The handler runs once on the
    /// caller's thread, after joining the indexer.
    fn gatherWithBlockCopyingReporting(
        bams: impl IntoIterator<Item = impl AsRef<Path>>,
        output: impl AsRef<Path>,
        createIndex: bool,
        createMd5: bool,
        report: impl FnOnce(&Path, io::Error),
    ) -> io::Result<()> {
        let output = output.as_ref();
        let index = createIndex.then(|| output.with_extension("bai"));
        let log = Log::getInstance("htsjdk.samtools.BamFileIoUtils");
        let indexed = Self::with_output(output, createMd5, index.as_deref(), report, |out| {
            for (i, path) in bams.into_iter().enumerate() {
                let input = path.as_ref();
                log.info([format!(
                    "Block copying {} ...",
                    std::path::absolute(input)?.display()
                )]);
                Self::blockCopyBamFile(input, &mut *out, i != 0, true)?;
            }
            out.write_all(&Constants::EMPTY_GZIP_BLOCK)
        })?;
        if let Some(index) = index.filter(|_| indexed) {
            let written = output.metadata()?.modified()?;
            if written > index.metadata()?.modified()?
                && OpenOptions::new()
                    .write(true)
                    .open(&index)
                    .and_then(|f| f.set_modified(SystemTime::now()))
                    .is_err()
            {
                eprint!(
                    "Index file is older than BAM file for {} and unable to resolve this",
                    std::path::absolute(output)?.display()
                );
            }
        }
        Ok(())
    }
    fn with_output(
        path: &Path,
        md5: bool,
        index: Option<&Path>,
        report: impl FnOnce(&Path, io::Error),
        action: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    ) -> io::Result<bool> {
        let file = File::create(path).map_err(|e| {
            io::Error::new(
                e.kind(),
                RuntimeIOException::withMessageAndCause(format!("{}: {e}", path.display()), e),
            )
        })?;
        if md5 {
            let digest = append(path, FileExtensions::MD5);
            let writer = Md5CalculatingOutputStream::new(file, Some(&digest));
            Self::with_index(writer, index, report, action, |mut w| w.close())
        } else {
            Self::with_index(file, index, report, action, |mut w| w.flush())
        }
    }
    fn with_index<W: Write>(
        mut output: W,
        index: Option<&Path>,
        report: impl FnOnce(&Path, io::Error),
        action: impl FnOnce(&mut dyn Write) -> io::Result<()>,
        close: impl FnOnce(W) -> io::Result<()>,
    ) -> io::Result<bool> {
        if let Some(path) = index {
            Indexed::copy(output, path, action, close, report)
        } else {
            action(&mut output)?;
            close(output)?;
            Ok(false)
        }
    }
}
