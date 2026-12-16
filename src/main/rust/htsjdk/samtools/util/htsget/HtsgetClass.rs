//! htsget data classes. Both names are lowercase in the Java API.

/// HTSJDK's htsget enums use the compiler-provided Java Enum operations.
macro_rules! htsget_enum {
    ($name:ident, $($item:ident),+ $(,)?) => {
        #[allow(non_camel_case_types)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name { $($item),+ }

        #[allow(non_snake_case)]
        impl $name {
            pub const fn values() -> &'static [Self] {
                &[$(Self::$item),+]
            }

            pub const fn name(self) -> &'static str {
                match self { $(Self::$item => stringify!($item)),+ }
            }

            pub const fn ordinal(self) -> i32 {
                self as i32
            }

            pub fn valueOf(name: &str) -> Result<Self, String> {
                match name {
                    $(stringify!($item) => Ok(Self::$item),)+
                    _ => Err(format!("No enum constant htsjdk.samtools.util.htsget.{}.{name}", stringify!($name))),
                }
            }

            pub fn valueOfNullable(name: Option<&str>) -> Result<Self, String> {
                Self::valueOf(name.ok_or("Name is null")?)
            }

            pub const fn compareTo(&self, other: &Self) -> i32 {
                self.ordinal() - other.ordinal()
            }

            pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
                other.into() == Some(self)
            }

            /// A stable per-enum token. JVM identity hashes vary by process.
            pub const fn hashCode(self) -> i32 {
                self.ordinal() + 1
            }

            pub fn toString(&self) -> String {
                self.to_string()
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.name())
            }
        }
    };
}
pub(super) use htsget_enum;

htsget_enum!(HtsgetClass, body, header);
