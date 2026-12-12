//! Versioned, backend-independent evidence model for sparse workbook extraction.

use crate::address::{CellAddress, CellRange};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::{collections::BTreeMap, error::Error, fmt, str::FromStr, sync::Arc};

mod sheet_rules_model;
pub use sheet_rules_model::*;
mod pivots_model;
pub use pivots_model::*;
mod drawing_model;
pub use drawing_model::*;
mod rich_text_model;
pub use rich_text_model::*;
mod extended_metadata_model;
pub use extended_metadata_model::*;
mod extensions_model;
pub use extensions_model::*;

mod vendor_extensions_model;
pub use vendor_extensions_model::*;
mod cell_metadata_model;
pub use cell_metadata_model::*;
mod native_tables_model;
pub use native_tables_model::*;
mod auto_filters_model;
pub use auto_filters_model::*;
mod row_visibility;
pub(crate) use row_visibility::RowVisibility;

pub const SCHEMA_VERSION: &str = "2.0.0";

/// SHA-256 of original input bytes. Hashes are canonical lowercase hex.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileHash(Arc<str>);

impl FileHash {
    pub fn parse(value: &str) -> Result<Self, InvalidFileHash> {
        if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(InvalidFileHash);
        }
        Ok(Self(Arc::from(value.to_ascii_lowercase())))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for FileHash {
    type Err = InvalidFileHash;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl fmt::Display for FileHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Serialize for FileHash {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for FileHash {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).map_err(de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidFileHash;

impl fmt::Display for InvalidFileHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("file hash must contain exactly 64 SHA-256 hexadecimal digits")
    }
}
impl Error for InvalidFileHash {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFile {
    pub sha256: FileHash,
    pub size_bytes: u64,
    pub file_name: Option<String>,
}

/// A citation identifies input bytes and a stable sheet identity, not its name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceRef {
    pub file_hash: FileHash,
    pub sheet_id: String,
    pub range: CellRange,
}

impl SourceRef {
    pub fn citation(&self) -> String {
        // Escape separators in arbitrary future backend sheet IDs.
        let sheet = self.sheet_id.replace('%', "%25").replace('!', "%21");
        format!("sha256:{}!{}!{}", self.file_hash, sheet, self.range)
    }
}

pub type SourceReference = SourceRef;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectedFormat {
    OoxmlSpreadsheet,
    XmlSpreadsheet2003,
    Csv,
    Tsv,
    HanCell2010Binary,
    Biff8Spreadsheet,
    BiffSpreadsheet,
    OleCompound,
    ZipWithoutWorkbook,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractorInfo {
    pub name: String,
    pub version: String,
    pub backend: String,
    pub backend_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProducerInfo {
    pub application: Option<String>,
    pub version: Option<String>,
    pub source_part: String,
}

/// Saved OOXML core document properties. Dates retain their original text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreProperties {
    pub source_part: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionStatus {
    CompleteForSupportedScope,
    Partial,
    Unsupported,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverageStatus {
    Extracted,
    PresentButUnsupported,
    NotPresent,
    Unverified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureCoverage {
    pub feature: String,
    pub status: CoverageStatus,
    #[serde(default)]
    pub parts: Vec<String>,
    #[serde(default)]
    pub sheet_ids: Vec<String>,
    pub detail: Option<String>,
}

impl FeatureCoverage {
    pub fn new(feature: impl Into<String>, status: CoverageStatus) -> Self {
        Self {
            feature: feature.into(),
            status,
            parts: Vec::new(),
            sheet_ids: Vec::new(),
            detail: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub code: String,
    pub severity: Severity,
    pub message: String,
    pub part: Option<String>,
    pub source: Option<SourceRef>,
}

impl Diagnostic {
    pub fn new(code: impl Into<String>, severity: Severity, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            severity,
            message: message.into(),
            part: None,
            source: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DateSystem {
    Excel1900,
    Excel1904,
    #[default]
    Unknown,
    /// The 1900 date system of an explicitly Strict OOXML workbook.
    Gregorian1900,
}

/// Observed workbook `calcPr` attributes, without applying schema defaults or
/// treating calculation settings as proof that saved formula results are fresh.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalculationProperties {
    pub source_part: String,
    /// Preserve lexical values and unknown attributes as source evidence.
    pub attributes: BTreeMap<String, String>,
}

/// Identifier namespaces are distinct; their numeric values are not comparable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BinaryRecalculationIdKind {
    BiffRecalcId,
    #[serde(rename = "hancell_calc_id")]
    HanCellCalcId,
}

/// A physical workbook-global calculation identifier, without applying it or
/// treating it as proof of cache freshness. Repeated records stay in source order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryRecalculationId {
    pub source: BinaryRecordEvidence,
    pub kind: BinaryRecalculationIdKind,
    pub identifier: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Workbook {
    pub schema_version: String,
    pub source: SourceFile,
    pub format: DetectedFormat,
    pub format_version: Option<String>,
    pub producer: Option<ProducerInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_properties: Option<CoreProperties>,
    pub extractor: ExtractorInfo,
    pub extraction_status: ExtractionStatus,
    pub coverage: Vec<FeatureCoverage>,
    pub diagnostics: Vec<Diagnostic>,
    pub date_system: DateSystem,
    pub date_system_attribute: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calculation_properties: Option<CalculationProperties>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub binary_recalculation_ids: Vec<BinaryRecalculationId>,
    pub sheets: Vec<Sheet>,
    pub defined_names: Vec<DefinedName>,
    pub external_references: Vec<ExternalReference>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pivot_caches: Vec<PivotCache>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub binary_pivot_caches: Vec<BinaryPivotCache>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub native_table_records: Vec<NativeTableRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<Person>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub xml_maps: Vec<XmlMapInfo>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cell_metadata: Vec<CellMetadataPart>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rich_value_parts: Vec<RichValuePart>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extension_content: Vec<ExtensionContent>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opaque_extensions: Vec<OpaqueExtensionContent>,
    pub package_parts: Vec<PackagePart>,
    pub styles: Styles,
    pub derived: Vec<DerivedContent>,
}

impl Workbook {
    pub fn new(source: SourceFile, format: DetectedFormat, extractor: ExtractorInfo) -> Self {
        Self {
            schema_version: SCHEMA_VERSION.to_owned(),
            source,
            format,
            extractor,
            format_version: None,
            producer: None,
            core_properties: None,
            extraction_status: ExtractionStatus::CompleteForSupportedScope,
            coverage: Vec::new(),
            diagnostics: Vec::new(),
            date_system: DateSystem::Unknown,
            date_system_attribute: None,
            calculation_properties: None,
            binary_recalculation_ids: Vec::new(),
            sheets: Vec::new(),
            defined_names: Vec::new(),
            external_references: Vec::new(),
            pivot_caches: Vec::new(),
            binary_pivot_caches: Vec::new(),
            native_table_records: Vec::new(),
            people: Vec::new(),
            xml_maps: Vec::new(),
            cell_metadata: Vec::new(),
            rich_value_parts: Vec::new(),
            extension_content: Vec::new(),
            opaque_extensions: Vec::new(),
            package_parts: Vec::new(),
            styles: Styles::default(),
            derived: Vec::new(),
        }
    }

    pub fn source_ref(&self, sheet_id: impl Into<String>, range: CellRange) -> SourceRef {
        SourceRef {
            file_hash: self.source.sha256.clone(),
            sheet_id: sheet_id.into(),
            range,
        }
    }

    pub fn sheet_by_id(&self, id: &str) -> Option<&Sheet> {
        self.sheets.iter().find(|sheet| sheet.id == id)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SheetVisibility {
    #[default]
    Visible,
    Hidden,
    VeryHidden,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sheet {
    pub id: String,
    pub name: String,
    /// Saved OOXML name before ST_Xstring decoding, when it differs from `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_raw: Option<String>,
    pub order: u32,
    pub visibility: SheetVisibility,
    pub part: String,
    pub source_sheet_id: Option<String>,
    pub relationship_id: Option<String>,
    pub declared_bounds: Option<CellRange>,
    pub declared_bounds_raw: Option<String>,
    pub observed_bounds: Option<CellRange>,
    /// Stored cells, including explicit compressed-row repetitions, sorted by
    /// row then column. No merge fill.
    pub cells: Vec<Cell>,
    pub merges: Vec<MergedRange>,
    pub rows: Vec<RowMetadata>,
    /// OOXML `sheetFormatPr/@zeroHeight` sets the visibility of rows without a row record.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rows_hidden_by_default: bool,
    pub columns: Vec<ColumnMetadata>,
    pub hyperlinks: Vec<Hyperlink>,
    /// Comments targeting coordinates with no stored cell record.
    pub unattached_comments: Vec<UnattachedComment>,
    /// Text in worksheet drawing shapes, in drawing order. Geometry and macros
    /// remain unsupported; these paragraphs are stored document content.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drawing_text: Vec<DrawingText>,
    /// Saved chart data in source order, when chart extraction is enabled.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub charts: Vec<Chart>,
    /// Pictures in worksheet drawings, in drawing order. Only metadata is
    /// stored here; the picture bytes stay in the source workbook.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<SheetImage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_validations: Option<DataValidations>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data_validation_extensions: Vec<DataValidationsExtension>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub threaded_comments: Vec<ThreadedComment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pivot_tables: Vec<PivotTable>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub binary_pivot_tables: Vec<BinaryPivotTable>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub xml_cell_bindings: Vec<XmlCellBinding>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub xml_table_bindings: Vec<XmlTableBinding>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub binary_auto_filter_records: Vec<BinaryAutoFilterRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_worksheet_auto_filter: Option<BinaryWorksheetAutoFilter>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub native_table_records: Vec<NativeTableRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub native_table_associations: Vec<NativeTableAssociation>,

    pub diagnostics: Vec<Diagnostic>,
}

impl Sheet {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        order: u32,
        part: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            name_raw: None,
            order,
            visibility: SheetVisibility::Visible,
            part: part.into(),
            source_sheet_id: None,
            relationship_id: None,
            declared_bounds: None,
            declared_bounds_raw: None,
            observed_bounds: None,
            cells: Vec::new(),
            merges: Vec::new(),
            rows: Vec::new(),
            rows_hidden_by_default: false,
            columns: Vec::new(),
            hyperlinks: Vec::new(),
            diagnostics: Vec::new(),
            unattached_comments: Vec::new(),
            drawing_text: Vec::new(),
            charts: Vec::new(),
            images: Vec::new(),
            data_validations: None,
            data_validation_extensions: Vec::new(),
            threaded_comments: Vec::new(),
            pivot_tables: Vec::new(),
            binary_pivot_tables: Vec::new(),
            xml_cell_bindings: Vec::new(),
            xml_table_bindings: Vec::new(),
            binary_auto_filter_records: Vec::new(),
            binary_worksheet_auto_filter: None,
            native_table_records: Vec::new(),
            native_table_associations: Vec::new(),
        }
    }

    /// Returns an explicit stored record. Missing records stay absent.
    pub fn cell(&self, address: CellAddress) -> Option<&Cell> {
        self.cells
            .binary_search_by_key(&address, |cell| cell.address)
            .ok()
            .map(|i| &self.cells[i])
    }

    pub fn is_row_hidden(&self, row: u32) -> bool {
        let mut records = self.rows.iter().filter(|meta| meta.row == row);
        match records.next() {
            Some(first) => first.hidden || records.any(|meta| meta.hidden),
            None => self.rows_hidden_by_default,
        }
    }

    pub fn is_column_hidden(&self, column: u32) -> bool {
        self.columns
            .iter()
            .any(|meta| meta.first <= column && column <= meta.last && meta.hidden)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrawingText {
    /// Saved object/group visibility when available; never inferred from geometry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    pub name: Option<String>,
    /// Cell markers when available; drawing offsets and group transforms are
    /// not interpreted, so this is an association rather than rendered bounds.
    pub anchor: Option<CellRange>,
    pub paragraphs: Vec<String>,
    pub source_part: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cell {
    pub address: CellAddress,
    pub stored: StoredCell,
    pub formula: Option<Box<Formula>>,
    pub style: Option<CellStyle>,
    pub comments: Vec<Comment>,
    pub derived: Vec<DerivedContent>,
    /// Original binary record evidence for legacy workbook cells. OOXML cells
    /// retain their existing lexical evidence and omit this optional field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_source: Option<Box<BinaryRecordEvidence>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Box<CellMetadataReference>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryRecordEvidence {
    pub stream: String,
    /// Byte offset of the physical record header in the extracted CFB stream.
    pub offset: u64,
    pub record_id: u16,
    /// Absolute stream offset of the bytes in `raw_hex` when only a cell's
    /// local portion of a multi-cell record is retained. Otherwise `raw_hex`
    /// contains the complete physical record at `offset`, including its header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_offset: Option<u64>,
    /// Exact source bytes, encoded as lowercase hexadecimal. Multi-cell records
    /// retain just the local style/value bytes identified by `raw_offset`.
    pub raw_hex: String,
}

impl Cell {
    pub fn new(address: CellAddress, stored: StoredCell) -> Self {
        Self {
            address,
            stored,
            formula: None,
            style: None,
            comments: Vec::new(),
            derived: Vec::new(),
            binary_source: None,
            metadata: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CellStorageType {
    #[default]
    Number,
    String,
    SharedString,
    InlineString,
    Boolean,
    Error,
    Date,
    Blank,
    Unknown,
}

/// Presence of the original scalar element, before interpretation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "text", rename_all = "snake_case")]
pub enum RawValue {
    #[default]
    Missing,
    Empty,
    Text(String),
}

impl RawValue {
    pub fn from_present_text(text: impl Into<String>) -> Self {
        let text = text.into();
        if text.is_empty() {
            Self::Empty
        } else {
            Self::Text(text)
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Missing => None,
            Self::Empty => Some(""),
            Self::Text(text) => Some(text),
        }
    }
}

/// Typed evidence; numeric/date lexical forms remain separately in RawValue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum CellValue {
    Blank,
    Number(
        #[serde(
            serialize_with = "serialize_finite_number",
            deserialize_with = "deserialize_finite_number"
        )]
        f64,
    ),
    String(String),
    Boolean(bool),
    Error(String),
    Date(String),
    Unsupported {
        storage_type: Option<String>,
        raw: Option<String>,
    },
}

fn serialize_finite_number<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    if !value.is_finite() {
        return Err(serde::ser::Error::custom(
            "numeric cell projection must be finite; preserve unsupported lexical evidence instead",
        ));
    }
    serializer.serialize_f64(*value)
}

fn deserialize_finite_number<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    let value = f64::deserialize(deserializer)?;
    if value.is_finite() {
        Ok(value)
    } else {
        Err(de::Error::custom("numeric cell projection must be finite"))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StoredCell {
    pub storage_type: CellStorageType,
    pub type_attribute: Option<String>,
    pub raw_value: RawValue,
    /// Original flattened inline/shared-string text, distinct from `<v>` indices.
    pub source_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rich_text: Option<Box<RichText>>,
    pub value: Option<CellValue>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormulaKind {
    #[default]
    Normal,
    Shared,
    Array,
    DataTable,
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Formula {
    /// Original expression, without inventing a leading '=' or expanding followers.
    pub text: String,
    pub kind: FormulaKind,
    pub type_attribute: Option<String>,
    pub reference: Option<String>,
    pub range: Option<CellRange>,
    pub shared_index: Option<u32>,
    pub attributes: BTreeMap<String, String>,
    pub cache: CachedResult,
    pub derived_expression: Option<DerivedContent>,
}

impl Formula {
    /// Reconstructed expression evidence, kept separate from original `text`.
    pub fn derived_expression_text(&self) -> Option<&str> {
        self.derived_expression.as_ref()?.value.as_str()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheFreshness {
    #[default]
    Unknown,
    IndependentlyVerified,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CachedResult {
    pub raw: RawValue,
    pub value: Option<CellValue>,
    pub freshness: CacheFreshness,
}

impl CachedResult {
    pub fn missing() -> Self {
        Self::default()
    }
    pub fn present_empty(value: Option<CellValue>) -> Self {
        Self {
            raw: RawValue::Empty,
            value,
            freshness: CacheFreshness::Unknown,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Styles {
    pub number_formats: Vec<NumberFormatDefinition>,
    pub cell_formats: Vec<CellFormat>,
    /// Base `cellStyleXfs` records; their indices are distinct from cell formats.
    pub cell_style_formats: Vec<CellFormat>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NumberFormatDefinition {
    pub id: u32,
    pub format_code: String,
    pub decoded_code: Option<String>,
    pub source_part: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellFormat {
    pub index: u32,
    pub number_format_id: Option<u32>,
    pub apply_number_format: Option<bool>,
    pub xf_id: Option<u32>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NumberFormatOrigin {
    BuiltIn,
    Custom,
    #[default]
    Unresolved,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellStyle {
    /// Resolved inherited format, separate from the original cell attributes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_number_format: Option<Box<EffectiveNumberFormat>>,
    /// Original OOXML s attribute when invalid or spelled as negative zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style_index_attribute: Option<String>,
    pub style_index: Option<u32>,
    pub number_format_id: Option<u32>,
    pub number_format_code: Option<String>,
    pub number_format_origin: NumberFormatOrigin,
    pub apply_number_format: Option<bool>,
    pub xf_id: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectiveNumberFormat {
    pub style_index: u32,
    /// cell, row, column, or default; base_xf_id identifies base inheritance.
    pub source: String,
    pub base_xf_id: Option<u32>,
    pub number_format_id: u32,
    pub number_format_code: Option<String>,
    pub number_format_origin: NumberFormatOrigin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergedRange {
    pub range: CellRange,
    pub anchor: CellAddress,
}

impl MergedRange {
    pub fn new(range: CellRange) -> Self {
        Self {
            anchor: range.start(),
            range,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RowMetadata {
    pub row: u32,
    pub hidden: bool,
    pub style_index: Option<u32>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ColumnMetadata {
    pub first: u32,
    pub last: u32,
    pub hidden: bool,
    pub style_index: Option<u32>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NameScope {
    Workbook,
    Sheet { sheet_id: String },
    Unresolved { local_sheet_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefinedName {
    pub name: String,
    pub definition: String,
    pub scope: NameScope,
    pub hidden: bool,
    pub attributes: BTreeMap<String, String>,
    pub resolved_ranges: Vec<SourceRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalReference {
    pub relationship_id: Option<String>,
    pub target: Option<String>,
    pub part: Option<String>,
    /// Canonical derived-formula index, one-based in `Workbook::external_references`.
    /// This is not the physical SUPBOOK index or an original formula spelling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formula_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_path: Option<ExternalVirtualPath>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalVirtualPath {
    pub base: ExternalPathBase,
    pub relative_path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalPathBase {
    Startup,
    AlternateStartup,
    Library,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rich_text: Option<RichText>,
    pub author: Option<String>,
    pub text: String,
    pub source_part: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnattachedComment {
    pub address: CellAddress,
    pub comment: Comment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hyperlink {
    pub range: CellRange,
    pub target: Option<String>,
    pub location: Option<String>,
    pub display: Option<String>,
    pub tooltip: Option<String>,
    pub relationship_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackagePart {
    pub path: String,
    pub content_type: Option<String>,
    pub size_bytes: u64,
    pub coverage: CoverageStatus,
}

/// Generated/inferred values always carry evidence and their method.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DerivedContent {
    pub kind: String,
    pub value: serde_json::Value,
    pub provenance: DerivationProvenance,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DerivationProvenance {
    pub method: String,
    pub version: Option<String>,
    pub sources: Vec<SourceRef>,
    pub assumptions: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash() -> FileHash {
        FileHash::parse(&"ab".repeat(32)).unwrap()
    }

    #[test]
    fn cache_presence_and_empty_string_do_not_collapse() {
        let missing = CachedResult::missing();
        let empty_unknown = CachedResult::present_empty(None);
        let empty_string = CachedResult::present_empty(Some(CellValue::String(String::new())));
        let zero = CachedResult {
            raw: RawValue::Text("0".into()),
            value: Some(CellValue::Number(0.0)),
            freshness: CacheFreshness::Unknown,
        };
        let states = [missing, empty_unknown, empty_string, zero];
        let json: Vec<_> = states
            .iter()
            .map(|v| serde_json::to_value(v).unwrap())
            .collect();
        assert_eq!(json[0]["raw"]["state"], "missing");
        assert_eq!(json[1]["raw"]["state"], "empty");
        assert_eq!(json[1]["value"], serde_json::Value::Null);
        assert_eq!(json[2]["value"]["type"], "string");
        assert_eq!(json[2]["value"]["value"], "");
        assert_eq!(json[3]["value"]["value"], 0.0);
        for (expected, encoded) in states.iter().zip(json) {
            let decoded: CachedResult = serde_json::from_value(encoded).unwrap();
            assert_eq!(expected, &decoded);
            assert_eq!(decoded.freshness, CacheFreshness::Unknown);
        }
    }

    #[test]
    fn sparse_lookup_preserves_absence_and_explicit_blank() {
        let mut sheet = Sheet::new("sheet:1", "서식", 0, "xl/worksheets/sheet1.xml");
        let a1 = "A1".parse().unwrap();
        sheet.cells.push(Cell::new(
            a1,
            StoredCell {
                value: Some(CellValue::Blank),
                ..StoredCell::default()
            },
        ));
        assert_eq!(sheet.cell(a1).unwrap().stored.value, Some(CellValue::Blank));
        assert!(sheet.cell("XFD1048576".parse().unwrap()).is_none());
    }

    #[test]
    fn empty_inline_text_does_not_invent_a_value_element() {
        let inline = StoredCell {
            storage_type: CellStorageType::InlineString,
            type_attribute: Some("inlineStr".into()),
            raw_value: RawValue::Missing,
            source_text: Some(String::new()),
            value: Some(CellValue::String(String::new())),
            rich_text: None,
        };
        let encoded = serde_json::to_value(&inline).unwrap();
        assert_eq!(encoded["raw_value"]["state"], "missing");
        assert_eq!(encoded["source_text"], "");
        assert_eq!(encoded["value"]["type"], "string");
        assert_eq!(
            serde_json::from_value::<StoredCell>(encoded).unwrap(),
            inline
        );
    }

    #[test]
    fn citations_bind_original_bytes_sheet_identity_and_range() {
        let original = SourceRef {
            file_hash: hash(),
            sheet_id: "sheet:2".into(),
            range: "A1:C3".parse().unwrap(),
        };
        let mut changed = original.clone();
        changed.file_hash = FileHash::parse(&"cd".repeat(32)).unwrap();
        assert_ne!(original.citation(), changed.citation());
        changed = original.clone();
        changed.sheet_id = "sheet:3".into();
        assert_ne!(original.citation(), changed.citation());
        assert_eq!(
            serde_json::from_str::<SourceRef>(&serde_json::to_string(&original).unwrap()).unwrap(),
            original
        );
    }

    #[test]
    fn invalid_file_hashes_cannot_enter_by_deserialization() {
        assert!(
            FileHash::parse(&"AB".repeat(32))
                .unwrap()
                .as_str()
                .starts_with("ab")
        );
        for invalid in ["", "sha256:abc", "../file", &"z".repeat(64)] {
            assert!(FileHash::parse(invalid).is_err());
            assert!(serde_json::from_value::<FileHash>(serde_json::json!(invalid)).is_err());
        }
    }

    #[test]
    fn original_formula_metadata_does_not_gain_an_expression() {
        let follower = Formula {
            kind: FormulaKind::Shared,
            type_attribute: Some("shared".into()),
            shared_index: Some(0),
            ..Formula::default()
        };
        let roundtrip: Formula =
            serde_json::from_str(&serde_json::to_string(&follower).unwrap()).unwrap();
        assert_eq!(roundtrip.shared_index, Some(0));
        assert_eq!(roundtrip.text, "");
        assert!(roundtrip.derived_expression.is_none());
        assert_eq!(roundtrip.cache.raw, RawValue::Missing);
    }

    #[test]
    fn nonfinite_numbers_cannot_silently_serialize_as_null() {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(serde_json::to_string(&CellValue::Number(value)).is_err());
        }
        assert!(serde_json::to_string(&CellValue::Number(f64::MAX)).is_ok());
    }
}
