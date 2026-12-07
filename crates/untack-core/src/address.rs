//! Strict, bounded A1 coordinates. Ranges never allocate a dense rectangle.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::{error::Error, fmt, str::FromStr};

pub const MAX_ROWS: u32 = 1_048_576;
pub const MAX_COLUMNS: u32 = 16_384;

/// One-based physical coordinates, ordered by row then column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CellAddress {
    row: u32,
    column: u32,
}

impl CellAddress {
    pub fn new(row: u32, column: u32) -> Result<Self, AddressError> {
        if row == 0 || row > MAX_ROWS || column == 0 || column > MAX_COLUMNS {
            return Err(AddressError::OutOfBounds);
        }
        Ok(Self { row, column })
    }

    pub fn from_zero_based(row: u32, column: u32) -> Result<Self, AddressError> {
        Self::new(
            row.checked_add(1).ok_or(AddressError::OutOfBounds)?,
            column.checked_add(1).ok_or(AddressError::OutOfBounds)?,
        )
    }

    pub fn row(self) -> u32 {
        self.row
    }
    pub fn column(self) -> u32 {
        self.column
    }
    pub fn zero_based(self) -> (u32, u32) {
        (self.row - 1, self.column - 1)
    }
    /// Recognize a syntactically valid address with its high coordinates
    /// clipped to worksheet bounds. Use only for compatibility recovery.
    pub(crate) fn parse_clipped(value: &str) -> Result<Self, AddressError> {
        Self::parse_with_bounds(value, true)
    }
    fn parse_with_bounds(value: &str, clip: bool) -> Result<Self, AddressError> {
        let bytes = value.as_bytes();
        let (column, suffix) = parse_column(bytes.strip_prefix(b"$").unwrap_or(bytes), clip)?;
        let row = parse_row(suffix.strip_prefix(b"$").unwrap_or(suffix), clip)?;
        Ok(Self { row, column })
    }
}

fn parse_column(bytes: &[u8], clip: bool) -> Result<(u32, &[u8]), AddressError> {
    let mut index = 0;
    let mut column = 0_u32;
    while let Some(byte) = bytes.get(index).filter(|byte| byte.is_ascii_alphabetic()) {
        column = column * 26 + u32::from(byte.to_ascii_uppercase() - b'A' + 1);
        if column > MAX_COLUMNS {
            if !clip {
                return Err(AddressError::OutOfBounds);
            }
            column = MAX_COLUMNS;
        }
        index += 1;
    }
    if index == 0 {
        return Err(AddressError::InvalidSyntax);
    }
    Ok((column, &bytes[index..]))
}

fn parse_row(bytes: &[u8], clip: bool) -> Result<u32, AddressError> {
    if bytes.is_empty() || bytes[0] == b'0' || !bytes.iter().all(u8::is_ascii_digit) {
        return Err(AddressError::InvalidSyntax);
    }
    let mut row = 0_u32;
    for byte in bytes {
        row = row * 10 + u32::from(byte - b'0');
        if row > MAX_ROWS {
            if !clip {
                return Err(AddressError::OutOfBounds);
            }
            row = MAX_ROWS;
        }
    }
    Ok(row)
}

impl FromStr for CellAddress {
    type Err = AddressError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse_with_bounds(value, false)
    }
}

impl fmt::Display for CellAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut letters = [0_u8; 3];
        let mut remaining = self.column;
        let mut index = letters.len();
        while remaining > 0 {
            index -= 1;
            letters[index] = b'A' + ((remaining - 1) % 26) as u8;
            remaining = (remaining - 1) / 26;
        }
        // Letters are constructed from ASCII A..Z.
        write!(
            f,
            "{}{}",
            std::str::from_utf8(&letters[index..]).unwrap(),
            self.row
        )
    }
}

impl Serialize for CellAddress {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for CellAddress {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(de::Error::custom)
    }
}

/// Inclusive rectangular bounds. Iteration must filter sparse records instead
/// of walking every possible coordinate between these endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CellRange {
    start: CellAddress,
    end: CellAddress,
}

impl CellRange {
    /// Parse a user selection. Whole rows and columns expand to worksheet bounds.
    /// The resulting range serializes as ordinary A1 endpoints.
    pub fn parse_selection(value: &str) -> Result<Self, AddressError> {
        if let Some((start, end)) = value.split_once(':') {
            let start = start.strip_prefix('$').unwrap_or(start).as_bytes();
            let end = end.strip_prefix('$').unwrap_or(end).as_bytes();
            if start.is_empty() || end.is_empty() {
                return value.parse();
            }
            if start.iter().chain(end).all(u8::is_ascii_alphabetic) {
                return Self::new(
                    CellAddress {
                        row: 1,
                        column: parse_column(start, false)?.0,
                    },
                    CellAddress {
                        row: MAX_ROWS,
                        column: parse_column(end, false)?.0,
                    },
                );
            }
            if start.iter().chain(end).all(u8::is_ascii_digit) {
                return Self::new(
                    CellAddress {
                        row: parse_row(start, false)?,
                        column: 1,
                    },
                    CellAddress {
                        row: parse_row(end, false)?,
                        column: MAX_COLUMNS,
                    },
                );
            }
        }
        value.parse()
    }

    pub fn new(start: CellAddress, end: CellAddress) -> Result<Self, AddressError> {
        if start.row > end.row || start.column > end.column {
            return Err(AddressError::ReversedRange);
        }
        Ok(Self { start, end })
    }

    pub fn single(address: CellAddress) -> Self {
        Self {
            start: address,
            end: address,
        }
    }
    pub fn start(self) -> CellAddress {
        self.start
    }
    pub fn end(self) -> CellAddress {
        self.end
    }
    pub fn is_single(self) -> bool {
        self.start == self.end
    }
    pub fn width(self) -> u32 {
        self.end.column - self.start.column + 1
    }
    pub fn height(self) -> u32 {
        self.end.row - self.start.row + 1
    }
    pub fn cell_count(self) -> u64 {
        u64::from(self.width()) * u64::from(self.height())
    }

    pub fn contains(self, address: CellAddress) -> bool {
        self.start.row <= address.row
            && address.row <= self.end.row
            && self.start.column <= address.column
            && address.column <= self.end.column
    }

    pub(crate) fn contains_range(self, other: Self) -> bool {
        self.contains(other.start) && self.contains(other.end)
    }

    pub fn intersects(self, other: Self) -> bool {
        self.start.row <= other.end.row
            && other.start.row <= self.end.row
            && self.start.column <= other.end.column
            && other.start.column <= self.end.column
    }

    pub(crate) fn intersection(self, other: Self) -> Option<Self> {
        Self::new(
            CellAddress {
                row: self.start.row.max(other.start.row),
                column: self.start.column.max(other.start.column),
            },
            CellAddress {
                row: self.end.row.min(other.end.row),
                column: self.end.column.min(other.end.column),
            },
        )
        .ok()
    }

    /// Expand only the bounds; this creates no cells.
    pub fn include(self, address: CellAddress) -> Self {
        self.envelope(Self::single(address))
    }

    pub(crate) fn envelope(self, other: Self) -> Self {
        Self {
            start: CellAddress {
                row: self.start.row.min(other.start.row),
                column: self.start.column.min(other.start.column),
            },
            end: CellAddress {
                row: self.end.row.max(other.end.row),
                column: self.end.column.max(other.end.column),
            },
        }
    }
}

impl From<CellAddress> for CellRange {
    fn from(address: CellAddress) -> Self {
        Self::single(address)
    }
}

impl FromStr for CellRange {
    type Err = AddressError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.split_once(':') {
            Some((start, end)) => Self::new(start.parse()?, end.parse()?),
            None => Ok(Self::single(value.parse()?)),
        }
    }
}

impl fmt::Display for CellRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_single() {
            self.start.fmt(f)
        } else {
            write!(f, "{}:{}", self.start, self.end)
        }
    }
}

impl Serialize for CellRange {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for CellRange {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressError {
    InvalidSyntax,
    OutOfBounds,
    ReversedRange,
}

impl fmt::Display for AddressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidSyntax => {
                "expected a single A1 address or A1:B2 range without a sheet qualifier"
            }
            Self::OutOfBounds => "address exceeds OOXML bounds A1:XFD1048576",
            Self::ReversedRange => "range end must be at or after its start in both dimensions",
        })
    }
}
impl Error for AddressError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_addresses_and_absolute_input_roundtrip() {
        for (input, canonical, row, column) in [
            ("A1", "A1", 1, 1),
            ("z9", "Z9", 9, 26),
            ("$a$1", "A1", 1, 1),
            ("AA$42", "AA42", 42, 27),
            ("XFD1048576", "XFD1048576", MAX_ROWS, MAX_COLUMNS),
        ] {
            let address: CellAddress = input.parse().unwrap();
            assert_eq!(address.to_string(), canonical);
            assert_eq!((address.row(), address.column()), (row, column));
            assert_eq!(address, canonical.parse().unwrap());
            assert_eq!(
                address,
                serde_json::from_value(serde_json::json!(input)).unwrap()
            );
        }
    }

    #[test]
    fn invalid_coordinates_fail_instead_of_getting_clamped() {
        for input in [
            "",
            "A",
            "1",
            "A0",
            "A01",
            "$A",
            "$$A1",
            "A$$1",
            " A1",
            "A1 ",
            "Sheet1!A1",
            "'서식'!A1",
            "R1C1",
            "A1:B2",
            "A-1",
            "A+1",
            "Ａ1",
            "A١",
            "A1x",
            "XFE1",
            "A1048577",
            "ZZZZZZZZZZZZZZ1",
            "A9999999999999999999999",
        ] {
            assert!(input.parse::<CellAddress>().is_err(), "accepted {input:?}");
        }
        assert!(CellAddress::new(0, 1).is_err());
        assert!(CellAddress::from_zero_based(u32::MAX, 0).is_err());
    }

    #[test]
    fn ranges_reject_reversal_sheet_qualifiers_and_multiple_areas() {
        for input in [
            "A1:", ":A1", "B1:A1", "A2:B1", "A1:B2:C3", "A1,B2", "A:A", "1:2",
        ] {
            assert!(input.parse::<CellRange>().is_err(), "accepted {input:?}");
        }
        let single: CellRange = "A1:A1".parse().unwrap();
        assert!(single.is_single());
        assert_eq!(single.to_string(), "A1");
    }

    #[test]
    fn axis_selections_expand_and_keep_strict_range_parsing() {
        for (input, expanded) in [
            ("B:D", "B1:D1048576"),
            ("$b:$d", "B1:D1048576"),
            ("$XFD:XFD", "XFD1:XFD1048576"),
            ("4:7", "A4:XFD7"),
            ("$4:$7", "A4:XFD7"),
            ("1048576:1048576", "A1048576:XFD1048576"),
        ] {
            let selection = CellRange::parse_selection(input).unwrap();
            assert_eq!(selection, expanded.parse().unwrap());
            assert_eq!(serde_json::to_value(selection).unwrap(), expanded);
            assert!(input.parse::<CellRange>().is_err());
            assert!(serde_json::from_value::<CellRange>(serde_json::json!(input)).is_err());
        }
    }

    #[test]
    fn axis_selections_reject_mixed_reversed_and_out_of_bounds_inputs() {
        for input in [
            "B",
            "4",
            "B:",
            ":4",
            "A:4",
            "B1:D",
            "A:4:7",
            "'Sheet'!A:A",
            "1:2,3:4",
            "0:1",
            "01:2",
            "$$A:B",
        ] {
            assert_eq!(
                CellRange::parse_selection(input),
                Err(AddressError::InvalidSyntax),
                "{input}"
            );
        }
        for input in ["D:B", "7:4"] {
            assert_eq!(
                CellRange::parse_selection(input),
                Err(AddressError::ReversedRange),
                "{input}"
            );
        }
        for input in ["A:XFE", "1:1048577", "A:ZZZZZZZZZZ", "1:999999999999999"] {
            assert_eq!(
                CellRange::parse_selection(input),
                Err(AddressError::OutOfBounds),
                "{input}"
            );
        }
    }

    #[test]
    fn whole_sheet_range_is_constant_size_and_counts_without_overflow() {
        let range: CellRange = "A1:XFD1048576".parse().unwrap();
        assert_eq!(range.cell_count(), 17_179_869_184);
        assert!(range.contains("XFD1048576".parse().unwrap()));
        assert!(range.intersects("B2:C3".parse().unwrap()));
        assert_eq!(std::mem::size_of_val(&range), 16);
        let expanded = CellRange::single("B2".parse().unwrap()).include("A1".parse().unwrap());
        assert_eq!(expanded.to_string(), "A1:B2");
    }

    #[test]
    fn row_major_order_matches_sparse_binary_search() {
        let mut addresses: Vec<CellAddress> = ["A2", "B1", "A1"]
            .iter()
            .map(|s| s.parse().unwrap())
            .collect();
        addresses.sort();
        assert_eq!(
            addresses
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            ["A1", "B1", "A2"]
        );
    }
}
