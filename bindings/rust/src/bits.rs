use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

/// An arbitrary-width, nonempty, MSB-first four-state value.
///
/// Leading zeros are significant for equality. Use [`Bits::as_u128`] or
/// [`Bits::as_u64`] when comparing known values across different widths.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Bits(String);

impl Bits {
    /// Parse a binary string. X and Z are accepted in either case.
    pub fn new(value: impl Into<String>) -> Result<Self> {
        Self::try_from(value.into())
    }

    /// The original width in bits.
    pub fn width(&self) -> usize {
        self.0.len()
    }

    /// MSB-first bits using the alphabet `01xz`.
    pub fn bits(&self) -> &str {
        &self.0
    }

    /// True if every bit is either 0 or 1.
    pub fn is_known(&self) -> bool {
        !self.0.contains(['x', 'z'])
    }

    /// Read a single known bit.
    pub fn as_bool(&self) -> Result<bool> {
        match self.bits() {
            "1" => Ok(true),
            "0" => Ok(false),
            "x" | "z" => Err(Error::Unknown(self.0.clone())),
            _ => Err(Error::Invalid("expected a one-bit signal".into())),
        }
    }

    /// Read a known unsigned value. Leading zeros do not count toward overflow.
    pub fn as_u128(&self) -> Result<u128> {
        if !self.is_known() {
            return Err(Error::Unknown(self.0.clone()));
        }
        u128::from_str_radix(self.bits(), 2).map_err(|_| Error::Overflow(128))
    }

    /// Read a known unsigned value that fits in a u64.
    pub fn as_u64(&self) -> Result<u64> {
        if !self.is_known() {
            return Err(Error::Unknown(self.0.clone()));
        }
        u64::from_str_radix(self.bits(), 2).map_err(|_| Error::Overflow(64))
    }
}

impl fmt::Display for Bits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.bits())
    }
}

impl TryFrom<String> for Bits {
    type Error = Error;

    fn try_from(mut value: String) -> Result<Self> {
        value.make_ascii_lowercase();
        if value.is_empty()
            || !value
                .bytes()
                .all(|b| matches!(b, b'0' | b'1' | b'x' | b'z'))
        {
            return Err(Error::Invalid(
                "expected a nonempty string of 0, 1, x and z".into(),
            ));
        }
        Ok(Self(value))
    }
}

impl FromStr for Bits {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::new(s)
    }
}

/// A value that can be driven or compared. Integers must be nonnegative.
/// Known bits are zero-extended by the simulator. X/Z values use the exact width.
pub trait IntoBits {
    /// Convert to a validated four-state value.
    fn into_bits(self) -> Result<Bits>;
}

impl IntoBits for Bits {
    fn into_bits(self) -> Result<Bits> {
        Ok(self)
    }
}

impl IntoBits for &Bits {
    fn into_bits(self) -> Result<Bits> {
        Ok(self.clone())
    }
}

impl IntoBits for bool {
    fn into_bits(self) -> Result<Bits> {
        u8::from(self).into_bits()
    }
}

impl IntoBits for &str {
    fn into_bits(self) -> Result<Bits> {
        Bits::new(self)
    }
}

impl IntoBits for String {
    fn into_bits(self) -> Result<Bits> {
        Bits::new(self)
    }
}

impl IntoBits for &String {
    fn into_bits(self) -> Result<Bits> {
        self.as_str().into_bits()
    }
}

macro_rules! integer {
    ($($ty:ty),+) => {$(
        impl IntoBits for $ty {
            fn into_bits(self) -> Result<Bits> {
                let unsigned = u128::try_from(self)
                    .map_err(|_| Error::Invalid("cannot drive a negative integer".into()))?;
                Ok(Bits(format!("{unsigned:b}")))
            }
        }
    )+};
}
integer!(
    u8, u16, u32, u64, u128, usize, i8, i16, i32, i64, i128, isize
);
