use clap::{Args, Parser, Subcommand, ValueEnum};
use std::{num::NonZeroU64, path::PathBuf};
use untack_core::{
    address::CellRange,
    extract::DelimitedFormat,
    model::FileHash,
    query::{FormulaCacheState, QueryOptions, SheetSelector},
    tables::FormulaView,
};

pub(crate) const DEFAULT_CHUNK_BYTES: u64 = 2048;

#[derive(Parser)]
#[command(
    name = "untack",
    version,
    about = "Read saved spreadsheet values, formulas and evidence",
    after_help = "For a cell question, locate it with untack find FILE --query LABEL --context 0.\nVerify the cited cell with untack read FILE --sheet-id ID --range A1 --cells-only.\nUse chunks for cited passages, export for Markdown, and extract for full audits."
)]
pub(crate) struct Cli {
    /// Read a workbook decryption password from a UTF-8 file (one trailing newline is removed).
    #[arg(long, global = true)]
    pub(crate) password_file: Option<PathBuf>,
    /// Read UTF-8 CSV or TSV as literal strings. Omit for automatic workbook detection.
    #[arg(long, global = true, value_name = "csv|tsv")]
    pub(crate) input_format: Option<DelimitedFormat>,
    #[command(subcommand)]
    pub(crate) command: Command,
}

#[derive(Subcommand)]
#[command(defer = true)]
pub(crate) enum Command {
    /// Emit cited passages for a search index.
    ///
    /// Index context_text with --with-context, or text by default. Keep the full
    /// record for citations. Verify a retrieved cell with read --sheet-id ID
    /// --range A1 --cells-only --expected-file-hash HASH.
    Chunks {
        file: PathBuf,
        #[command(flatten)]
        sheet: SheetArgs,
        /// Index this A1, whole-column, or whole-row range on the selected sheet.
        #[arg(long, requires = "sheet_selection", value_parser = CellRange::parse_selection)]
        range: Option<CellRange>,
        /// Skip hidden sheets, rows, columns and annotations.
        #[arg(long)]
        exclude_hidden: bool,
        /// Include saved picture names and alternative text.
        #[arg(long)]
        include_pictures: bool,
        /// Add context_text with sheet, format, addresses and tentative labels.
        #[arg(long)]
        with_context: bool,
        /// Maximum UTF-8 bytes in each record's text field (minimum 4).
        #[arg(long, default_value_t = DEFAULT_CHUNK_BYTES)]
        chunk_bytes: u64,
        /// Emit one resumable JSON page with up to this many records.
        #[arg(long)]
        page_size: Option<NonZeroU64>,
        /// Resume from the previous page's continuation token.
        #[arg(long, requires = "page_size")]
        continuation: Option<String>,
        /// Require the SHA-256 of the original workbook bytes to match.
        #[arg(long, value_name = "HASH")]
        expected_file_hash: Option<FileHash>,
        /// Save JSON Lines atomically and print a JSON receipt.
        #[arg(long, conflicts_with = "page_size")]
        output: Option<PathBuf>,
        /// Maximum bytes for each JSONL document, JSON page, or save receipt.
        #[arg(long, default_value_t = 8 * 1024 * 1024)]
        max_output_bytes: u64,
        #[arg(long)]
        limits: Option<PathBuf>,
    },
    /// Parse once and answer bounded JSON-line queries and chunk pages against that snapshot.
    Session(SessionArgs),
    /// Export Markdown for reading. Use find and read --cells-only for citations.
    ///
    /// Merged tables use inline HTML.
    Export {
        file: PathBuf,
        #[command(flatten)]
        sheet: SheetArgs,
        /// Require the SHA-256 of the original workbook bytes to match.
        #[arg(long, value_name = "HASH")]
        expected_file_hash: Option<FileHash>,
        /// Omit hidden sheets, rows, columns, and their attached content.
        #[arg(long)]
        exclude_hidden: bool,
        /// Keep readable sheets when a worksheet is missing or malformed.
        #[arg(long)]
        recover_sheets: bool,
        /// Save Markdown atomically; without this option, write Markdown to stdout.
        #[arg(long)]
        output: Option<PathBuf>,
        /// Maximum bytes for the Markdown document and, separately, the save receipt.
        #[arg(long, default_value_t = 8 * 1024 * 1024)]
        max_output_bytes: u64,
        #[arg(long)]
        limits: Option<PathBuf>,
    },
    /// View a worksheet range as HTML with saved results and inspectable evidence.
    View {
        file: PathBuf,
        #[command(flatten)]
        sheet: SheetArgs,
        /// Select an A1, whole-column, or whole-row range.
        #[arg(
            long,
            requires = "sheet_selection",
            required_unless_present = "defined_name",
            conflicts_with = "defined_name"
        )]
        range: Option<String>,
        /// Select an exact saved defined name for an absolute range on this sheet.
        #[arg(long, requires = "sheet_selection", value_name = "NAME")]
        defined_name: Option<String>,
        /// Require the SHA-256 of the original workbook bytes to match.
        #[arg(long, value_name = "HASH")]
        expected_file_hash: Option<FileHash>,
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long, default_value_t = 100)]
        max_rows: u32,
        #[arg(long, default_value_t = 32)]
        max_columns: u32,
        #[arg(long, default_value_t = 4096)]
        max_cell_bytes: usize,
        #[arg(long, default_value_t = 128 * 1024)]
        max_output_bytes: u64,
        #[arg(long)]
        limits: Option<PathBuf>,
    },
    /// List the pictures in worksheet drawings; optionally save their bytes to a directory.
    Images {
        file: PathBuf,
        #[command(flatten)]
        sheet: SheetArgs,
        /// Only list this picture ID, for example image3. Repeat the option for more IDs.
        #[arg(long = "image", value_name = "ID")]
        images: Vec<String>,
        /// Require the SHA-256 of the original workbook bytes to match.
        #[arg(long, value_name = "HASH")]
        expected_file_hash: Option<FileHash>,
        /// Save each selected picture as <ID>.<extension> in this directory.
        #[arg(long)]
        output_dir: Option<PathBuf>,
        /// Omit hidden pictures and pictures on hidden sheets or fully hidden cell ranges.
        #[arg(long)]
        exclude_hidden: bool,
        #[arg(long, default_value_t = 1024 * 1024)]
        max_output_bytes: u64,
        #[arg(long)]
        limits: Option<PathBuf>,
    },
    /// Read saved chart titles and series with source citations.
    Charts {
        file: PathBuf,
        #[command(flatten)]
        sheet: SheetArgs,
        #[command(flatten)]
        output: OutputArgs,
    },
    /// List saved formula results and their original cache states.
    FormulaCaches {
        file: PathBuf,
        #[command(flatten)]
        sheet: SheetArgs,
        /// Return only formula caches in this state.
        #[arg(long, value_enum)]
        state: Option<FormulaCacheStateArg>,
        #[command(flatten)]
        output: OutputArgs,
    },
    /// Read saved worksheet hyperlinks with source citations.
    Links {
        file: PathBuf,
        #[command(flatten)]
        sheet: SheetArgs,
        /// Filter the saved target, location, display, and tooltip by a case-sensitive substring.
        #[arg(long)]
        query: Option<String>,
        #[command(flatten)]
        output: OutputArgs,
    },
    /// List every sheet's identity, visibility, bounds, and stored record counts.
    Sheets {
        file: PathBuf,
        /// Omit hidden and very hidden sheets from the inventory.
        #[arg(long)]
        exclude_hidden: bool,
        /// Keep sheet names containing this exact, case-sensitive text.
        #[arg(long, value_name = "TEXT")]
        name_contains: Option<String>,
        /// Require this SHA-256 of the original workbook bytes.
        #[arg(long)]
        expected_file_hash: Option<FileHash>,
        /// Emit one resumable JSON page with up to this many sheets.
        #[arg(long)]
        page_size: Option<NonZeroU64>,
        /// Resume from the previous page's continuation token.
        #[arg(long, requires = "page_size")]
        continuation: Option<String>,
        /// Exact stdout JSON byte budget, including its trailing newline.
        #[arg(long, default_value_t = 64 * 1024)]
        max_output_bytes: u64,
        /// JSON file overriding the documented extraction/resource limits.
        #[arg(long)]
        limits: Option<PathBuf>,
    },
    /// Inventory sheets, coverage, metadata, and bounded cell previews.
    Inspect {
        file: PathBuf,
        #[command(flatten)]
        sheet: SheetArgs,
        #[command(flatten)]
        output: OutputArgs,
        /// Return this exact item kind. Repeat to select additional kinds.
        #[arg(long = "kind", value_name = "KIND")]
        kinds: Vec<String>,
        /// Include saved chart coverage and diagnostics.
        #[arg(long)]
        charts: bool,
        #[arg(long, default_value_t = 5)]
        preview_cells: u64,
    },
    /// Find a literal substring in stored cell values, saved results, and optional evidence.
    Find {
        file: PathBuf,
        #[arg(long)]
        query: String,
        #[command(flatten)]
        sheet: SheetArgs,
        /// Search within this A1 rectangle on the selected sheet.
        #[arg(long, requires = "sheet_selection")]
        range: Option<CellRange>,
        #[arg(long)]
        ignore_case: bool,
        /// Match canonically equivalent Unicode text using NFC.
        #[arg(long)]
        normalize_nfc: bool,
        /// Also match calendar dates derived from saved numbers in recognized date formats.
        #[arg(long)]
        calendar_dates: bool,
        #[arg(long)]
        formulas: bool,
        /// Also search saved comments and drawing text.
        #[arg(long)]
        annotations: bool,
        #[arg(long, default_value_t = 1)]
        context: u32,
        #[command(flatten)]
        output: OutputArgs,
    },
    /// Read stored cells in a range. Use --cells-only for values, formulas and citations.
    Read {
        file: PathBuf,
        #[command(flatten)]
        sheet: SheetArgs,
        /// Select an A1, whole-column, or whole-row range.
        #[arg(
            long,
            requires = "sheet_selection",
            required_unless_present = "defined_name",
            conflicts_with = "defined_name"
        )]
        range: Option<String>,
        /// Select an exact saved defined name for an absolute range on this sheet.
        #[arg(long, requires = "sheet_selection", value_name = "NAME")]
        defined_name: Option<String>,
        /// Return cell records only, retaining coverage, date system and sheet visibility.
        /// Use ordinary read or inspect for merge, row/column and workbook metadata.
        #[arg(long)]
        cells_only: bool,
        #[command(flatten)]
        output: OutputArgs,
    },
    /// Emit the complete canonical model; fail explicitly if its JSON exceeds the budget.
    Extract {
        file: PathBuf,
        /// Include saved chart data from supported workbook formats.
        #[arg(long)]
        charts: bool,
        #[arg(long, value_enum, default_value_t = Format::Json)]
        format: Format,
        #[arg(long, default_value_t = 8 * 1024 * 1024)]
        max_output_bytes: u64,
        /// JSON file overriding the documented extraction/resource limits.
        #[arg(long)]
        limits: Option<PathBuf>,
    },
    /// Suggest conservative sourced table regions and uncertain header/context roles.
    Tables {
        file: PathBuf,
        #[command(flatten)]
        sheet: SheetArgs,
        /// Require the SHA-256 of the original workbook bytes to match.
        #[arg(long, value_name = "HASH")]
        expected_file_hash: Option<FileHash>,
        #[arg(long, default_value_t = 100_000)]
        max_scanned_cells: usize,
        #[arg(long, default_value_t = 100)]
        max_candidates: usize,
        #[arg(long, default_value_t = 4096)]
        max_label_bytes: usize,
        #[arg(long, default_value_t = 2)]
        nearby_rows: u32,
        #[arg(long, default_value_t = 256 * 1024)]
        max_output_bytes: u64,
        #[arg(long)]
        limits: Option<PathBuf>,
    },
    /// Return a bounded Markdown or HTML table in JSON with exact citations.
    ReadTable {
        file: PathBuf,
        #[command(flatten)]
        sheet: SheetArgs,
        /// Select an A1, whole-column, or whole-row range.
        #[arg(
            long,
            requires = "sheet_selection",
            required_unless_present = "defined_name",
            conflicts_with = "defined_name"
        )]
        range: Option<String>,
        /// Select an exact saved defined name for an absolute range on this sheet.
        #[arg(long, requires = "sheet_selection", value_name = "NAME")]
        defined_name: Option<String>,
        /// Require the SHA-256 of the original workbook bytes to match.
        #[arg(long, value_name = "HASH")]
        expected_file_hash: Option<FileHash>,
        /// Table representation in the JSON envelope; HTML preserves observed merges.
        #[arg(long, value_enum, default_value_t = TableFormat::Markdown)]
        format: TableFormat,
        /// Show formula evidence or stored saved results; formulas are never evaluated.
        #[arg(long, value_enum, default_value_t = FormulaViewArg::Evidence)]
        formula_view: FormulaViewArg,
        /// Atomically save the rendered table and return a JSON receipt; replace an existing file.
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long, default_value_t = 100)]
        max_rows: u32,
        #[arg(long, default_value_t = 32)]
        max_columns: u32,
        #[arg(long, default_value_t = 4096)]
        max_cell_bytes: usize,
        #[arg(long, default_value_t = 128 * 1024)]
        max_output_bytes: u64,
        #[arg(long)]
        limits: Option<PathBuf>,
    },
}

#[derive(Args)]
pub(crate) struct SessionArgs {
    pub(crate) file: PathBuf,
    /// Include saved chart data in the snapshot for charts and chart coverage requests.
    #[arg(long)]
    pub(crate) charts: bool,
    /// Reuse a snapshot in this private cache directory. Password sessions bypass the cache.
    #[arg(long)]
    pub(crate) cache_dir: Option<PathBuf>,
    /// Maximum bytes per cache entry. Larger snapshots are not cached.
    #[arg(long, default_value_t = 512 * 1024 * 1024)]
    pub(crate) max_cache_bytes: u64,
    #[arg(long)]
    pub(crate) limits: Option<PathBuf>,
    #[arg(long, default_value_t = 1000)]
    pub(crate) max_requests: u64,
    #[arg(long, default_value_t = 65536)]
    pub(crate) max_request_bytes: u64,
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Format {
    Json,
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum TableFormat {
    Markdown,
    Html,
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum FormulaCacheStateArg {
    Missing,
    Empty,
    Error,
    Value,
}

impl From<FormulaCacheStateArg> for FormulaCacheState {
    fn from(value: FormulaCacheStateArg) -> Self {
        match value {
            FormulaCacheStateArg::Missing => Self::Missing,
            FormulaCacheStateArg::Empty => Self::Empty,
            FormulaCacheStateArg::Error => Self::Error,
            FormulaCacheStateArg::Value => Self::Value,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum FormulaViewArg {
    Evidence,
    SavedValues,
}

impl From<FormulaViewArg> for FormulaView {
    fn from(value: FormulaViewArg) -> Self {
        match value {
            FormulaViewArg::Evidence => Self::Evidence,
            FormulaViewArg::SavedValues => Self::SavedValues,
        }
    }
}

#[derive(Args)]
#[group(id = "sheet_selection", multiple = false)]
pub(crate) struct SheetArgs {
    /// Select one sheet by exact original name or stable ID.
    #[arg(long, value_name = "NAME_OR_ID")]
    pub(crate) sheet: Option<String>,
    /// Select one sheet by its exact stable ID from sheets or a source citation.
    #[arg(long, value_name = "ID")]
    pub(crate) sheet_id: Option<String>,
}

impl SheetArgs {
    pub(crate) fn selector(&self) -> Option<SheetSelector<'_>> {
        self.sheet_id
            .as_deref()
            .map(SheetSelector::Id)
            .or_else(|| self.sheet.as_deref().map(SheetSelector::NameOrId))
    }

    pub(crate) fn into_query_parts(self) -> (Option<String>, bool) {
        let exact_id = self.sheet_id.is_some();
        (self.sheet_id.or(self.sheet), exact_id)
    }
}

#[derive(Args)]
pub(crate) struct OutputArgs {
    /// Exclude hidden sheet/cell evidence. Visibility metadata remains inspectable.
    #[arg(long)]
    pub(crate) exclude_hidden: bool,
    #[arg(long, default_value_t = 100)]
    pub(crate) page_size: u64,
    #[arg(long)]
    pub(crate) continuation: Option<String>,
    /// Unicode scalar offset for every long text field; short fields stay complete.
    #[arg(long, default_value_t = 0)]
    pub(crate) text_offset: u64,
    #[arg(long, default_value_t = 256)]
    pub(crate) text_limit: u64,
    /// Item offset within every long metadata/context array.
    #[arg(long, default_value_t = 0)]
    pub(crate) array_offset: u64,
    #[arg(long, default_value_t = 32)]
    pub(crate) array_limit: u64,
    #[arg(long, default_value_t = 0)]
    pub(crate) object_offset: u64,
    #[arg(long, default_value_t = 32)]
    pub(crate) object_limit: u64,
    /// Override a text, array, or object offset by original JSON pointer, e.g. /stored/source_text=64.
    #[arg(long, value_parser = parse_window_offset)]
    pub(crate) window_offset: Vec<(String, u64)>,
    /// Required for nonzero window offsets to prevent recovery from changed bytes.
    #[arg(long)]
    pub(crate) expected_file_hash: Option<FileHash>,
    /// Exact stdout JSON byte budget, including its trailing newline.
    #[arg(long, default_value_t = 8 * 1024 * 1024)]
    pub(crate) max_output_bytes: u64,
    /// JSON file overriding the documented extraction/resource limits.
    #[arg(long)]
    pub(crate) limits: Option<PathBuf>,
}

impl OutputArgs {
    pub(crate) fn into_options(self) -> QueryOptions {
        QueryOptions {
            include_hidden: !self.exclude_hidden,
            page_size: self.page_size,
            text_offset: self.text_offset,
            text_limit: self.text_limit,
            array_offset: self.array_offset,
            array_limit: self.array_limit,
            object_offset: self.object_offset,
            object_limit: self.object_limit,
            window_offsets: self.window_offset.into_iter().collect(),
            max_output_bytes: self.max_output_bytes,
            continuation: self.continuation,
            expected_file_hash: self.expected_file_hash,
        }
    }
}

fn parse_window_offset(value: &str) -> Result<(String, u64), String> {
    let (path, offset) = value
        .rsplit_once('=')
        .ok_or("expected RFC6901_PATH=UNSIGNED_OFFSET")?;
    if !path.is_empty() && !path.starts_with('/') {
        return Err("window path must be an RFC 6901 JSON pointer".into());
    }
    Ok((
        path.into(),
        offset
            .parse()
            .map_err(|_| "window offset must be an unsigned integer")?,
    ))
}
