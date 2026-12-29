//! Copy and concatenate BAM files at BGZF block boundaries. When a header
//! shares a block with records, only that block needs to be recompressed.
#![allow(non_snake_case)]

use super::{
    util::{
        BlockCompressedFilePointerUtil as Pointer, BlockCompressedInputStream as Input,
        BlockCompressedOutputStream as Output, BlockCompressedStreamConstants as Constants,
        FileExtensions, FileTermination, IOUtil, Log, Md5CalculatingOutputStream,
    },
    BAMFileWriter, Defaults, SAMException, SAMFileHeader, SAMUtils, SamReaderFactory, SortOrder,
    StreamInflatingIndexingOutputStream as Indexed,
};
use std::{
    fs::File,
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

/// `new RuntimeIOException(e)` for a path that `java.nio.file.Files` could not open.
fn unopened(path: &Path, error: io::Error) -> io::Error {
    IOUtil::runtimeIO(error.kind(), IOUtil::nioOpenFailure(path, &error))
}

impl BamFileIoUtils {
    #[deprecated(note = "Use FileExtensions::BAM")]
    pub const BAM_FILE_EXTENSION: &'static str = FileExtensions::BAM;
    pub fn isBamFile(file: Option<&Path>) -> bool {
        file.and_then(Path::file_name)
            .is_some_and(|name| name.to_string_lossy().ends_with(FileExtensions::BAM))
    }
    /// Count the records of a BAM file from one stated length to the next, without looking into
    /// them. The blocks are inflated on the thread pool. HTSJDK has no such method. Its reader takes
    /// an empty block between two records for the end of the file. An index leads behind it, and
    /// this method goes on as well. If what follows such a block is no record, the count ends there.
    pub fn count_records(input: impl AsRef<Path>) -> io::Result<i64> {
        struct Members {
            input: Input<'static>,
            passed_empty: bool,
        }
        impl Read for Members {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                loop {
                    let count = self.input.readBuffer(bytes)?.max(0) as usize;
                    if count > 0 || bytes.is_empty() || self.input.at_end() {
                        return Ok(count);
                    }
                    self.passed_empty = true;
                }
            }
        }
        impl Members {
            fn skip(&mut self, count: u64) -> io::Result<()> {
                if io::copy(&mut self.take(count), &mut io::sink())? < count {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                Ok(())
            }
            fn number(&mut self) -> io::Result<u64> {
                let mut bytes = [0; 4];
                self.read_exact(&mut bytes)?;
                u32::try_from(i32::from_le_bytes(bytes))
                    .map(u64::from)
                    .map_err(|_| sam("A length in a BAM file is negative".into()))
            }
            /// Go over one record. False at the end of the file.
            fn record(&mut self, behind: &mut bool) -> io::Result<bool> {
                let mut length = [0; 4];
                self.passed_empty = false;
                let first = self.read(&mut length[..1]);
                *behind |= self.passed_empty;
                if first? == 0 {
                    return Ok(false);
                }
                match self.read_exact(&mut length[1..]) {
                    // HTSJDK stops here, also with one to three bytes left.
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
                    result => result?,
                }
                let size = i32::from_le_bytes(length);
                // The header of another file is no record, and neither is anything so short.
                if size < 32 || length == *b"BAM\x01" {
                    return Err(sam(format!("Invalid length of a record: {size}")));
                }
                self.skip(size as u64)?;
                Ok(true)
            }
        }
        let mut input = Input::fromFile(input)?;
        input.start_inflate();
        let mut members = Members {
            input,
            passed_empty: false,
        };
        members.skip(4)?;
        let text = members.number()?;
        members.skip(text)?;
        for _ in 0..members.number()? {
            let name = members.number()?;
            members.skip(name + 4)?;
        }
        let (mut count, mut behind) = (0, false);
        loop {
            match members.record(&mut behind) {
                Ok(true) => count += 1,
                Ok(false) => return Ok(count),
                Err(_) if behind => return Ok(count),
                Err(e) => return Err(e),
            }
        }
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
        let input = input.as_ref();
        let output = output.as_ref();
        // Upstream checks both permissions on the original input path.
        IOUtil::assertFileIsReadable(input).map_err(io::Error::other)?;
        IOUtil::assertFileIsWritable(input).map_err(io::Error::other)?;
        Input::assertNonDefectivePath(input)?;
        let original = SamReaderFactory::makeDefault()
            .getFileHeaderPath(input)
            .map_err(io::Error::other)?;
        let sort = header.getSortOrder();
        if sort != SortOrder::unsorted && sort != original.getSortOrder() {
            return Err(sam(format!(
                "Sort order of new header does not match the original file, needs to be {}",
                original.getSortOrder()
            )));
        }
        let index = createIndex.then(|| append(output, FileExtensions::BAI_INDEX));
        let file = File::create(output).map_err(|e| unopened(output, e))?;
        let index = index.as_deref();
        Self::with_output(file, output, createMd5, index, |out| {
            BAMFileWriter::writeHeader(&mut *out, header).map_err(io::Error::other)?;
            Self::blockCopyBamFile(input, out, true, false)
        })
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
        let mut file = File::open(path).map_err(|e| unopened(path, e))?;
        let termination = Input::checkTermination(path)?;
        if termination == FileTermination::DEFECTIVE {
            return Err(sam(format!(
                "{} does not have a valid GZIP block at the end of the file.",
                IOUtil::displayUri(path)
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
            position = Pointer::getBlockAddress(block.filePointer()?) as u64;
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
    // The size of the writes decides where a copy ends whose indexer failed.
    fn transfer(mut input: impl Read, mut output: impl Write, count: u64) -> io::Result<()> {
        let mut buffer = vec![0; count.min(Defaults::NON_ZERO_BUFFER_SIZE as u64) as usize];
        let mut remaining = count;
        while remaining > 0 {
            let limit = remaining.min(buffer.len() as u64) as usize;
            let n = match input.read(&mut buffer[..limit]) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Truncated BAM block",
                    ))
                }
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            output.write_all(&buffer[..n])?;
            remaining -= n as u64;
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
        let output = output.as_ref();
        let index = createIndex.then(|| output.with_extension("bai"));
        let log = Log::getInstance("htsjdk.samtools.BamFileIoUtils");
        let file = File::create(output).map_err(|e| IOUtil::fileStreamOpenFailure(output, e))?;
        Self::with_output(file, output, createMd5, index.as_deref(), |out| {
            for (i, path) in bams.into_iter().enumerate() {
                let input = path.as_ref();
                log.info([format!(
                    "Block copying {} ...",
                    IOUtil::displayPath(input).display()
                )]);
                Self::blockCopyBamFile(input, &mut *out, i != 0, true)?;
            }
            out.write_all(&Constants::EMPTY_GZIP_BLOCK)
        })?;
        if let Some(index) = index {
            if super::SamFiles::lastModified(output) > super::SamFiles::lastModified(&index)
                && File::open(&index)
                    .and_then(|f| f.set_modified(SystemTime::now()))
                    .is_err()
            {
                crate::err_print!(
                    "Index file is older than BAM file for {} and unable to resolve this",
                    IOUtil::displayPath(output).display()
                );
            }
        }
        Ok(())
    }
    fn with_output(
        file: File,
        path: &Path,
        md5: bool,
        index: Option<&Path>,
        action: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    ) -> io::Result<()> {
        if md5 {
            let digest = append(path, FileExtensions::MD5);
            let writer = Md5CalculatingOutputStream::new(file, Some(&digest));
            let close = |writer: &mut Md5CalculatingOutputStream<_>| {
                // The message of the RuntimeIOException around it
                writer.close_with_context(true)
            };
            Self::with_index(writer, close, index, action)
        } else {
            Self::with_index(file, File::flush, index, action)
        }
    }
    fn with_index<W: Write>(
        mut output: W,
        close: fn(&mut W) -> io::Result<()>,
        index: Option<&Path>,
        action: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    ) -> io::Result<()> {
        if let Some(path) = index {
            let mut writer = Indexed::closing(output, close, path)?;
            action(&mut writer)?;
            writer.close()
        } else {
            action(&mut output)?;
            close(&mut output)
        }
    }
}
