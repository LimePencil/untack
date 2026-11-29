//! Saved chart data and image relationship identities.
use super::*;

/// Saved chart data associated with its containing sheet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chart {
    pub title: Option<String>,
    pub source_part: String,
    /// Byte offset of the chart record in a native workbook stream.
    pub source_offset: Option<u64>,
    pub anchor: Option<CellRange>,
    pub series: Vec<ChartSeries>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChartSeries {
    pub kind: String,
    pub name: Option<String>,
    /// Category labels or saved horizontal values in an XY chart.
    pub categories: Vec<ChartPoint>,
    pub values: Vec<ChartPoint>,
    /// Saved sizes in a bubble chart.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bubble_sizes: Vec<ChartPoint>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChartPoint {
    /// Zero-based position in the saved series cache.
    pub index: u32,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrawingRelationshipReference {
    pub relationship_id: String,
    pub relationship_type: String,
    pub target: String,
    pub external: bool,
    pub resolved_part: Option<String>,
}

/// The format of a picture's bytes, identified from the bytes themselves or,
/// when they are not recognized, from the format that the workbook declares.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageFormat {
    Png,
    Jpeg,
    Gif,
    Bmp,
    Tiff,
    Webp,
    Svg,
    Emf,
    Wmf,
    Pict,
    #[default]
    Unknown,
}

impl ImageFormat {
    /// The usual file extension, or `bin` for an unknown format.
    pub fn extension(self) -> &'static str {
        self.names().0
    }

    pub fn content_type(self) -> Option<&'static str> {
        self.names().1
    }

    fn names(self) -> (&'static str, Option<&'static str>) {
        match self {
            Self::Png => ("png", Some("image/png")),
            Self::Jpeg => ("jpg", Some("image/jpeg")),
            Self::Gif => ("gif", Some("image/gif")),
            Self::Bmp => ("bmp", Some("image/bmp")),
            Self::Tiff => ("tif", Some("image/tiff")),
            Self::Webp => ("webp", Some("image/webp")),
            Self::Svg => ("svg", Some("image/svg+xml")),
            Self::Emf => ("emf", Some("image/emf")),
            Self::Wmf => ("wmf", Some("image/wmf")),
            Self::Pict => ("pct", Some("image/x-pict")),
            Self::Unknown => ("bin", None),
        }
    }
}

/// Where a drawing refers to picture bytes, inside or outside the workbook.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ImageSource {
    /// A package part, for example `xl/media/image1.png`.
    Part { path: String },
    /// A one-based entry in the binary OfficeArt picture store.
    Store { index: u32 },
    /// A linked picture. The target is never fetched.
    Linked { target: String },
    /// The drawing refers to a picture whose bytes could not be found; a
    /// diagnostic says why.
    #[default]
    Missing,
}

/// A picture that a worksheet drawing stores. The model keeps only the
/// metadata. Use [`crate::images::ImageReader`] to get the picture bytes.
///
/// The anchor is the cell range of the saved drawing markers. Offsets inside
/// the cells, rotation, crop and group transforms are not interpreted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheetImage {
    /// Workbook-unique identifier in sheet order, then drawing order: `image1`,
    /// `image2`, ... Extraction assigns it after all sheets are read.
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The saved alternative text, when the drawing has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Saved visibility when available; never inferred from geometry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    pub anchor: Option<CellRange>,
    pub format: ImageFormat,
    pub content_type: Option<String>,
    /// Size of the bytes that the reader returns. Absent without stored bytes.
    pub size_bytes: Option<u64>,
    /// SHA-256 of the bytes that the reader returns. Absent without stored bytes.
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_px: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_px: Option<u32>,
    /// The drawing part or binary stream that refers to the picture.
    pub drawing_part: String,
    pub source: ImageSource,
}
