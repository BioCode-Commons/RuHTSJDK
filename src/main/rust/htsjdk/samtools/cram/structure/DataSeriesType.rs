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

//! Native CRAM series types, in HTSJDK declaration order.
#![allow(non_camel_case_types, non_snake_case)]

/// Shared Java Enum operations for the CRAM metadata declarations.
macro_rules! structure_enum {
    ($ty:ident, $package:literal, $($variant:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
        pub enum $ty { $($variant),+ }

        impl $ty {
            pub const fn values() -> &'static [Self] {
                &[$( Self::$variant ),+]
            }

            pub const fn ordinal(self) -> i32 { self as i32 }

            pub const fn name(self) -> &'static str {
                match self { $(Self::$variant => stringify!($variant)),+ }
            }

            pub fn valueOf(name: &str) -> Result<Self, String> {
                match name {
                    $(stringify!($variant) => Ok(Self::$variant),)+
                    _ => Err(format!("No enum constant {}.{}.{}", $package, stringify!($ty), name)),
                }
            }

            pub fn valueOfNullable(name: Option<&str>) -> Result<Self, String> {
                Self::valueOf(name.ok_or("Name is null")?)
            }

            pub const fn compareTo(&self, other: &Self) -> i32 {
                self.ordinal() - other.ordinal()
            }

            pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
                other.into().is_some_and(|value| value == self)
            }

            /// Java's process-specific enum identity hash has no portable
            /// numeric value. Use a distinct stable token per constant here.
            pub const fn hashCode(self) -> i32 { self.ordinal() + 1 }

            pub fn toString(&self) -> String { self.to_string() }
        }

        impl std::fmt::Display for $ty {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.name())
            }
        }
    };
}
pub(super) use structure_enum;

structure_enum!(
    DataSeriesType,
    "htsjdk.samtools.cram.structure",
    BYTE,
    INT,
    LONG,
    BYTE_ARRAY,
);
