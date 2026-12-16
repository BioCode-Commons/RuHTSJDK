//! Selection rules in the declaration order of the HTSJDK enum.
#![allow(non_snake_case)]

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum HtsQueryRule {
    OVERLAPPING,
    CONTAINED,
}

impl HtsQueryRule {
    pub const fn values() -> [Self; 2] {
        [Self::OVERLAPPING, Self::CONTAINED]
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::OVERLAPPING => "OVERLAPPING",
            Self::CONTAINED => "CONTAINED",
        }
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn compareTo(self, other: Self) -> i32 {
        self.ordinal() - other.ordinal()
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        match name {
            "OVERLAPPING" => Ok(Self::OVERLAPPING),
            "CONTAINED" => Ok(Self::CONTAINED),
            _ => Err(format!(
                "No enum constant htsjdk.beta.plugin.interval.HtsQueryRule.{name}"
            )),
        }
    }
    pub fn valueOfNullable(name: Option<&str>) -> Result<Self, String> {
        Self::valueOf(name.ok_or("Name is null")?)
    }
}

impl std::fmt::Display for HtsQueryRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}
