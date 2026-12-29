// Clean-room unit 02: iteration order of java.util.HashMap and HashSet.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/hash_map.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 02.

//! What a Java key shows of itself in public, and the keys which Java has boxed classes for.

use core::cmp::Ordering;

/// What a Java key shows of itself in public.
pub trait JavaKey {
    /// `Object.hashCode()`.
    fn hash_code(&self) -> i32;

    /// `Object.equals(Object)`.
    fn equals(&self, other: &Self) -> bool;

    /// `Comparable.compareTo`, or `None` where Java's `HashMap` does not call it.
    ///
    /// It is called only between two keys of one class, and only if that class itself declares `implements Comparable<C>`
    /// with `C` being exactly the class (experiment P11.A; `String`, the boxed numbers, `Character`, `Boolean`, `BigInteger`,
    /// `BigDecimal`, `Duration`, `File`, .. do). Return `None`
    /// - if the class does not implement `Comparable` (`List`, `Optional`, most records), or the keys are of different classes;
    /// - if it inherits the declaration from a superclass or from an interface other than `Comparable`
    ///   (`java.time.LocalDate`, `java.sql.Timestamp`, `java.nio.file.Path`);
    /// - if the type argument is anything but the class (`Comparable<Object>`, `Comparable<Pair<A, B>>` of a generic class
    ///   `Pair<A, B>`), or missing.
    ///
    /// The answer matters only for keys with equal hash codes in a crowded bucket. Where it is `None` or `Equal` there although
    /// the keys are not equal, the order of the map is not determined; see [`super::JavaHashMap::order_is_determined`].
    fn compare_to(&self, _other: &Self) -> Option<Ordering> {
        None
    }

    /// `getClass().getName()`, or `None` for the null reference. Needed only if one map holds keys of several classes: between
    /// two of them with equal hash codes the name decides (experiments P12.C, P12.D). The default stands for "all of one class".
    fn class_name(&self) -> Option<&str> {
        Some("")
    }
}

/// `None` is Java's null key: hash code 0, equal to itself only (experiments P03.C, P12.C).
impl<T: JavaKey> JavaKey for Option<T> {
    #[inline]
    fn hash_code(&self) -> i32 {
        self.as_ref().map_or(0, T::hash_code)
    }
    #[inline]
    fn equals(&self, other: &Self) -> bool {
        match (self, other) {
            (Some(a), Some(b)) => a.equals(b),
            (None, None) => true,
            _ => false,
        }
    }
    fn compare_to(&self, other: &Self) -> Option<Ordering> {
        match (self, other) {
            (Some(a), Some(b)) => a.compare_to(b),
            _ => None,
        }
    }
    fn class_name(&self) -> Option<&str> {
        self.as_ref().and_then(T::class_name)
    }
}

/// A shared key behaves as the key.
impl<T: JavaKey + ?Sized> JavaKey for std::rc::Rc<T> {
    #[inline]
    fn hash_code(&self) -> i32 {
        (**self).hash_code()
    }
    #[inline]
    fn equals(&self, other: &Self) -> bool {
        (**self).equals(other)
    }
    fn compare_to(&self, other: &Self) -> Option<Ordering> {
        (**self).compare_to(other)
    }
    fn class_name(&self) -> Option<&str> {
        (**self).class_name()
    }
}

/// A shared key behaves as the key.
impl<T: JavaKey + ?Sized> JavaKey for std::sync::Arc<T> {
    #[inline]
    fn hash_code(&self) -> i32 {
        (**self).hash_code()
    }
    #[inline]
    fn equals(&self, other: &Self) -> bool {
        (**self).equals(other)
    }
    fn compare_to(&self, other: &Self) -> Option<Ordering> {
        (**self).compare_to(other)
    }
    fn class_name(&self) -> Option<&str> {
        (**self).class_name()
    }
}

/// Hash codes after the Javadoc of the class; all of these classes declare `Comparable<itself>`.
macro_rules! boxed {
    ($t:ty, $name:literal, $v:ident => $hash:expr) => {
        impl JavaKey for $t {
            #[inline]
            fn hash_code(&self) -> i32 {
                let $v = *self;
                $hash
            }
            #[inline]
            fn equals(&self, other: &Self) -> bool {
                self == other
            }
            #[inline]
            fn compare_to(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
            fn class_name(&self) -> Option<&str> {
                Some($name)
            }
        }
    };
}
boxed!(i32, "java.lang.Integer", v => v);
boxed!(i16, "java.lang.Short", v => v as i32);
boxed!(i8, "java.lang.Byte", v => v as i32);
boxed!(u16, "java.lang.Character", v => v as i32);
boxed!(i64, "java.lang.Long", v => (v ^ ((v as u64) >> 32) as i64) as i32);
boxed!(bool, "java.lang.Boolean", v => if v { 1231 } else { 1237 });

/// `Double.doubleToLongBits`: every NaN gives the same bits (Javadoc).
fn double_bits(v: f64) -> u64 {
    if v.is_nan() {
        0x7ff8_0000_0000_0000
    } else {
        v.to_bits()
    }
}

/// `java.lang.Double`: `equals` compares `doubleToLongBits`; in `compareTo` -0.0 is less than 0.0 and NaN is the greatest.
impl JavaKey for f64 {
    #[inline]
    fn hash_code(&self) -> i32 {
        let b = double_bits(*self);
        (b ^ (b >> 32)) as i32
    }
    #[inline]
    fn equals(&self, other: &Self) -> bool {
        double_bits(*self) == double_bits(*other)
    }
    fn compare_to(&self, other: &Self) -> Option<Ordering> {
        let canonical = |v: f64| f64::from_bits(double_bits(v));
        Some(canonical(*self).total_cmp(&canonical(*other)))
    }
    fn class_name(&self) -> Option<&str> {
        Some("java.lang.Double")
    }
}

/// `java.lang.String`: a sequence of UTF-16 units, surrogates without a partner allowed. The hash code is computed once.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct JavaString {
    hash: i32,
    units: Box<[u16]>,
}

/// `String.hashCode()`: s[0]*31^(n-1) + s[1]*31^(n-2) + ... + s[n-1] in 32-bit arithmetic (Javadoc).
pub fn string_hash_code(units: impl IntoIterator<Item = u16>) -> i32 {
    units.into_iter().fold(0i32, |h, u| h.wrapping_mul(31).wrapping_add(u as i32))
}

impl JavaString {
    pub fn from_units(units: impl Into<Box<[u16]>>) -> Self {
        let units = units.into();
        JavaString { hash: string_hash_code(units.iter().copied()), units }
    }
    pub fn units(&self) -> &[u16] {
        &self.units
    }
}

impl From<&str> for JavaString {
    fn from(s: &str) -> Self {
        JavaString::from_units(s.encode_utf16().collect::<Vec<u16>>())
    }
}

/// `String.compareTo`: by UTF-16 units, a prefix before the longer string.
impl PartialOrd for JavaString {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for JavaString {
    fn cmp(&self, other: &Self) -> Ordering {
        self.units.cmp(&other.units)
    }
}

impl core::fmt::Display for JavaString {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&String::from_utf16_lossy(&self.units))
    }
}

impl core::fmt::Debug for JavaString {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:?}", String::from_utf16_lossy(&self.units))
    }
}

impl JavaKey for JavaString {
    #[inline]
    fn hash_code(&self) -> i32 {
        self.hash
    }
    #[inline]
    fn equals(&self, other: &Self) -> bool {
        self == other
    }
    fn compare_to(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
    fn class_name(&self) -> Option<&str> {
        Some("java.lang.String")
    }
}

/// Rust strings as `java.lang.String`, for text without unpaired surrogates.
macro_rules! text {
    ($($t:ty),*) => {$(
        impl JavaKey for $t {
            fn hash_code(&self) -> i32 {
                if self.is_ascii() {
                    string_hash_code(self.bytes().map(u16::from))
                } else {
                    string_hash_code(self.encode_utf16())
                }
            }
            #[inline]
            fn equals(&self, other: &Self) -> bool {
                self == other
            }
            fn compare_to(&self, other: &Self) -> Option<Ordering> {
                Some(compare_text(self, other))
            }
            fn class_name(&self) -> Option<&str> {
                Some("java.lang.String")
            }
        }
    )*};
}
text!(String, &str, Box<str>);

/// `String.compareTo` for Rust strings.
pub(crate) fn compare_text(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}
