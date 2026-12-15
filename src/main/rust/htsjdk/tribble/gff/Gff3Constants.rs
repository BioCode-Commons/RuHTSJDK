//! Field separators, directive prefixes and standard keys in GFF3.
#[derive(Clone, Copy, Debug, Default)]
pub struct Gff3Constants;
impl Gff3Constants {
    pub const fn new() -> Self {
        Self
    }
    pub const FIELD_DELIMITER: char = '\t';
    pub const ATTRIBUTE_DELIMITER: char = ';';
    pub const KEY_VALUE_SEPARATOR: char = '=';
    pub const VALUE_DELIMITER: char = ',';
    pub const COMMENT_START: &'static str = "#";
    pub const DIRECTIVE_START: &'static str = "##";
    pub const UNDEFINED_FIELD_VALUE: &'static str = ".";
    pub const PARENT_ATTRIBUTE_KEY: &'static str = "Parent";
    pub const END_OF_LINE_CHARACTER: char = '\n';
    pub const ID_ATTRIBUTE_KEY: &'static str = "ID";
    pub const NAME_ATTRIBUTE_KEY: &'static str = "Name";
    pub const ALIAS_ATTRIBUTE_KEY: &'static str = "Alias";
}
