//! Common VCF plugin methods. Version declarations in the child modules
//! supply their own magic strings, decoders and supported encoders.
#![allow(non_snake_case)]
use crate::htsjdk::{
    beta::{
        io::bundle::{BundleResourceError as Error, SignatureStream},
        plugin::variants::VariantsCodec,
    },
    io::IOPath,
    samtools::util::FileExtensions,
};

pub trait VCFCodec: VariantsCodec {
    fn getSignatureString(&self) -> &'static str;
    fn matchesURI(&self, path: &dyn IOPath) -> Result<bool, Error> {
        for ext in [
            FileExtensions::VCF,
            FileExtensions::COMPRESSED_VCF,
            FileExtensions::COMPRESSED_VCF_BGZ,
        ] {
            if path.hasExtension(ext)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn matchesSignature(&self, stream: &mut SignatureStream, source: &str) -> Result<bool, Error> {
        let signature = self.getSignatureString().as_bytes();
        let mut bytes = vec![0; signature.len()];
        let read = stream.read_decompressed(&mut bytes).map_err(|e| {
            Error::io(
                format!("Failure reading signature from stream for {source}"),
                e,
            )
        })?;
        if read == 0 {
            return Err(Error::new(
                "htsjdk.beta.exception.HtsjdkIOException",
                format!("0 bytes read from input stream for {source}"),
            ));
        }
        Ok(bytes == signature)
    }
}

macro_rules! version_codec {
    ($name:ident, $version:ident, $major:literal, $minor:literal, $magic:literal, $decoder:ident $(, $encoder:ident)?) => {
        use $crate::htsjdk::{
            beta::{
                io::bundle::{Bundle, BundleResourceError as Error, SignatureStream},
                plugin::{
                    variants::{VariantsCodec,VariantsDecoder,VariantsDecoderOptions,VariantsEncoder,VariantsEncoderOptions,VariantsFormats},
                    HtsCodec,HtsContentType,HtsVersion,Upgradeable,
                },
            },
            io::IOPath,
            samtools::util::BlockCompressedStreamConstants,
        };
        use super::super::{VCFCodec,VariantsCodecUtils as Utils};
        #[derive(Clone, Copy, Default, Debug)]
        #[allow(non_camel_case_types)]
        pub struct $name;
        impl $name {
            pub const $version:HtsVersion=HtsVersion::new($major,$minor,0);
            pub const fn new()->Self{Self}
        }
        impl VCFCodec for $name {
            fn getSignatureString(&self)->&'static str{$magic}
        }
        impl Upgradeable for $name {
            // The bool-only interface reports no upgrade. The fallible
            // codec method below exposes the original unsupported exception.
            fn runVersionUpgrade(&mut self,_source:&HtsVersion,_target:&HtsVersion)->bool{false}
        }
        impl HtsCodec<VariantsDecoderOptions,VariantsEncoderOptions> for $name {
            type Decoder=dyn VariantsDecoder;
            type Encoder=dyn VariantsEncoder;
            fn getContentType(&self)->HtsContentType{Self::variantsContentType()}
            fn getFileFormat(&self)->&str{VariantsFormats::VCF}
            fn getVersion(&self)->HtsVersion{Self::$version}
            fn className(&self)->&'static str{
                concat!("htsjdk.beta.codecs.variants.vcf.vcfv",stringify!($major),"_",stringify!($minor),".",stringify!($name))
            }
            fn canDecodeURI(&self,path:&dyn IOPath)->Result<bool,Error>{self.matchesURI(path)}
            fn canDecodeSignature(&self,stream:&mut SignatureStream,source:&str)->Result<bool,Error>{
                self.matchesSignature(stream,source)
            }
            fn getSignatureLength(&self)->i32{self.getSignatureString().len() as i32}
            fn getSignatureProbeLength(&self)->i32{BlockCompressedStreamConstants::MAX_COMPRESSED_BLOCK_SIZE as i32}
            fn getDecoder(&self,bundle:&Bundle,options:&VariantsDecoderOptions)->Result<Box<Self::Decoder>,Error>{
                Ok(Box::new(super::$decoder::new(bundle,options)?))
            }
            fn getEncoder(&self,bundle:&Bundle,options:&VariantsEncoderOptions)->Result<Box<Self::Encoder>,Error>{
                super::super::vcf_codec::version_codec!(@encoder bundle, options $(, $encoder)?)
            }
            fn tryRunVersionUpgrade(&mut self,_source:&HtsVersion,_target:&HtsVersion)->Result<bool,Error>{
                Err(Utils::unsupported("Version upgrade not yet implemented"))
            }
        }
    };
    (@encoder $bundle:ident,$options:ident,$encoder:ident) => {
        Ok(Box::new(super::$encoder::new($bundle,$options)?))
    };
    (@encoder $bundle:ident,$options:ident) => {{
        let _ = ($bundle,$options);
        Err(Utils::unsupported("Version v4.3 VCF encoder not yet implemented"))
    }};
}
pub(super) use version_codec;
