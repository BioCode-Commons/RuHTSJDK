//! htsget field names in the order of the mandatory SAM columns.

super::htsget_class::htsget_enum!(
    HtsgetRequestField,
    QNAME,
    FLAG,
    RNAME,
    POS,
    MAPQ,
    CIGAR,
    RNEXT,
    PNEXT,
    TLEN,
    SEQ,
    QUAL,
);
