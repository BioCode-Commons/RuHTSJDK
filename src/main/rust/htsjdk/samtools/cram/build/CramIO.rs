/*
 * ****************************************************************************
 * Copyright 2013 EMBL-EBI
 * <p/>
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * <p/>
 * http://www.apache.org/licenses/LICENSE-2.0
 * <p/>
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 * ****************************************************************************
 */

//! CRAM file-definition, SAM header payload and EOF marker I/O.
#![allow(non_snake_case)]

use super::super::{
    common::{CRAMVersion, CramVersions},
    io::CramInput,
    structure::{AlignmentContext, ContainerHeader, CramHeader},
};
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::{util::FileExtensions, SAMFileHeader, SAMTextHeaderCodec};
use std::io::{self, ErrorKind, Write};

#[derive(Clone, Copy, Debug, Default)]
pub struct CramIO;

impl CramIO {
    pub const CRAM_FILE_EXTENSION: &'static str = FileExtensions::CRAM;
    pub const ZERO_B_EOF_MARKER: [u8; 30] = [
        0x0b, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xe0, 0x45, 0x4f, 0x46, 0x00, 0x00,
        0x00, 0x00, 0x01, 0x00, 0x00, 0x01, 0x00, 0x06, 0x06, 0x01, 0x00, 0x01, 0x00, 0x01, 0x00,
    ];
    pub const ZERO_F_EOF_MARKER: [u8; 38] = [
        0x0f, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0x0f, 0xe0, 0x45, 0x4f, 0x46, 0x00, 0x00,
        0x00, 0x00, 0x01, 0x00, 0x05, 0xbd, 0xd9, 0x4f, 0x00, 0x01, 0x00, 0x06, 0x06, 0x01, 0x00,
        0x01, 0x00, 0x01, 0x00, 0xee, 0x63, 0x01, 0x4b,
    ];
    pub const EOF_ALIGNMENT_START: i32 = AlignmentContext::EOF_ALIGNMENT_START;
    pub const EOF_BLOCK_SIZE_V3: i32 = ContainerHeader::EOF_BLOCK_SIZE_V3;
    pub const EOF_BLOCK_SIZE_V2: i32 = ContainerHeader::EOF_BLOCK_SIZE_V2;
    pub const EOF_ALIGNMENT_SPAN: i32 = AlignmentContext::EOF_ALIGNMENT_SPAN;

    pub fn writeCramEOF(
        version: &CRAMVersion,
        output: &mut (impl Write + ?Sized),
    ) -> io::Result<i64> {
        let marker: &[u8] = if version.compatibleWith(&CramVersions::CRAM_v3) {
            &Self::ZERO_F_EOF_MARKER
        } else if version.compatibleWith(&CramVersions::CRAM_v2_1) {
            &Self::ZERO_B_EOF_MARKER
        } else {
            return Err(thrown::argument(
                ErrorKind::InvalidInput,
                format!("Unrecognized CRAM version {version}"),
            ));
        };
        output.write_all(marker)?;
        Ok(marker.len() as i64)
    }

    /// The version fields are written as low bytes without a support check.
    pub fn writeCramHeader(
        header: &CramHeader,
        output: &mut (impl Write + ?Sized),
    ) -> io::Result<i64> {
        let version = header.getCRAMVersion();
        output.write_all(&CramHeader::MAGIC)?;
        output.write_all(&[version.getMajor() as u8])?;
        output.write_all(&[version.getMinor() as u8])?;
        output.write_all(header.getId())?;
        Ok(i64::from(CramHeader::CRAM_HEADER_LENGTH))
    }

    /// Read exactly the 26-byte file definition. Missing version bytes
    /// become -1 and take the unsupported-version path. Only the ID field
    /// uses Java DataInputStream.readFully semantics.
    pub fn readCramHeader(input: &mut (impl CramInput + ?Sized)) -> io::Result<CramHeader> {
        for byte in CramHeader::MAGIC {
            if input.read_byte()? != i32::from(byte) {
                return Err(thrown::runtime(
                    ErrorKind::InvalidData,
                    "Input does not have a valid CRAM header.",
                ));
            }
        }
        let version = CRAMVersion::new(input.read_byte()?, input.read_byte()?);
        if !CramVersions::isSupportedVersion(&version) {
            return Err(thrown::runtime(
                ErrorKind::InvalidData,
                format!("CRAM version {version} is not supported"),
            ));
        }
        let mut header = CramHeader::new(version, None);
        let mut offset = 0;
        while offset < CramHeader::CRAM_ID_LENGTH {
            let remaining = CramHeader::CRAM_ID_LENGTH - offset;
            let count = input.read_range(header.getIdMut(), offset, remaining)?;
            if count < 0 {
                return Err(io::Error::new(
                    ErrorKind::UnexpectedEof,
                    "java.io.EOFException",
                ));
            }
            if count > remaining {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "read exceeded requested length",
                ));
            }
            offset += count;
        }
        Ok(header)
    }

    /// Prefix the UTF-8 SAM header text with its little-endian byte length.
    pub fn samHeaderToByteArray(header: &SAMFileHeader) -> io::Result<Vec<u8>> {
        let mut data = vec![0; 4];
        SAMTextHeaderCodec::new().encode(&mut data, header)?;
        let size = i32::try_from(data.len() - 4).map_err(|_| {
            io::Error::new(ErrorKind::InvalidInput, "SAM header exceeds i32 length")
        })?;
        data[..4].copy_from_slice(&size.to_le_bytes());
        Ok(data)
    }
}
