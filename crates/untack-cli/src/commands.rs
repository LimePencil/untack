use crate::{
    args::{Cli, Command, FormulaViewArg, SheetArgs, TableFormat},
    canonical, images,
    input::{check_expected_file_hash, check_output_limit, load_limits, read_password},
    output, session,
};
use std::mem::ManuallyDrop;
use untack_core::{
    address::CellRange,
    chunks::{self, ChunkError, ChunkPageError, ChunkPageRequest, ChunkSelection},
    export::{self, MarkdownRecoveryError},
    extract::{
        ExtractOptions, SheetInventory, extract_canonical_with_output_limit, extract_chunk_source,
        extract_compact_canonical_path, extract_delimited_path, extract_path_with_options,
        extract_range_read_path_with_format, extract_sheet_inventory_path_with_format,
    },
    limits::Limits,
    model::{ExtractionStatus, Workbook},
    query::{
        self, FindRequest, InspectRequest, ReadRequest, ResponseStatus, SheetInventoryPageRequest,
    },
    spreadsheet::OpenOptions,
    tables::{self, FormulaView, MarkdownLimits, TableOptions},
};

pub(crate) enum CommandOutput {
    Bytes(Vec<u8>, u8),
    Written(u8),
}

fn extraction_exit(status: ExtractionStatus) -> u8 {
    match status {
        ExtractionStatus::CompleteForSupportedScope => 0,
        ExtractionStatus::Partial => 2,
        ExtractionStatus::Unsupported | ExtractionStatus::Failed => 1,
    }
}

fn extract_output_error(mut error: (String, String), charts: bool) -> (String, String) {
    if charts && error.0 == "output_limit" {
        error.1 = "canonical JSON exceeds the output budget. Use charts to recover saved chart data. Use inspect, find, or read for other evidence, or raise the configured output limit.".into();
    }
    error
}

pub(crate) fn run(cli: Cli) -> Result<CommandOutput, (String, String)> {
    // Global flags can appear on opposite sides of the subcommand.
    if cli.input_format.is_some() && cli.password_file.is_some() {
        return Err((
            "invalid_arguments".into(),
            "--input-format cannot be combined with --password-file".into(),
        ));
    }
    if let Command::Session(args) = cli.command {
        return session::run(args, cli.password_file.as_deref(), cli.input_format)
            .map(CommandOutput::Written);
    }
    run_workbook(cli)
}

fn run_workbook(cli: Cli) -> Result<CommandOutput, (String, String)> {
    let cli = Cli {
        command: match cli.command {
            Command::View {
                file,
                sheet,
                range,
                defined_name,
                expected_file_hash,
                output,
                max_rows,
                max_columns,
                max_cell_bytes,
                max_output_bytes,
                limits,
            } => Command::ReadTable {
                file,
                sheet,
                range,
                defined_name,
                expected_file_hash,
                output,
                max_rows,
                max_columns,
                max_cell_bytes,
                max_output_bytes,
                limits,
                format: TableFormat::Html,
                formula_view: FormulaViewArg::SavedValues,
            },
            command => command,
        },
        ..cli
    };
    let (file, limits_path, max_output) = match &cli.command {
        Command::Inspect { file, output, .. }
        | Command::Find { file, output, .. }
        | Command::Read { file, output, .. }
        | Command::Links { file, output, .. }
        | Command::Charts { file, output, .. }
        | Command::FormulaCaches { file, output, .. } => {
            (file, output.limits.as_ref(), output.max_output_bytes)
        }
        Command::Sheets {
            file,
            limits,
            max_output_bytes,
            ..
        }
        | Command::Chunks {
            file,
            limits,
            max_output_bytes,
            ..
        }
        | Command::Images {
            file,
            limits,
            max_output_bytes,
            ..
        }
        | Command::Extract {
            file,
            limits,
            max_output_bytes,
            ..
        }
        | Command::Tables {
            file,
            limits,
            max_output_bytes,
            ..
        }
        | Command::ReadTable {
            file,
            limits,
            max_output_bytes,
            ..
        }
        | Command::Export {
            file,
            limits,
            max_output_bytes,
            ..
        } => (file, limits.as_ref(), *max_output_bytes),
        Command::View { .. } => unreachable!("view was normalized to HTML read-table"),
        Command::Session(_) => unreachable!("session uses streaming dispatch"),
    };
    let limits = load_limits(limits_path)?;
    check_output_limit(max_output, &limits)?;
    let password = cli
        .password_file
        .as_deref()
        .map(read_password)
        .transpose()?;

    // One-shot commands let process exit reclaim the parsed workbook. Dropping
    // millions of records individually adds measurable time. Sessions use
    // their own dispatch and drop their workbooks normally.
    if let Command::Extract { charts, .. } = &cli.command
        && password.is_none()
        && cli.input_format.is_none()
    {
        let extract = if max_output > canonical::MAX_BUFFERED_JSON_BYTES as u64 {
            extract_compact_canonical_path
        } else {
            extract_canonical_with_output_limit
        };
        let mut snapshot = ManuallyDrop::new(
            extract(
                file,
                &limits,
                ExtractOptions {
                    include_charts: *charts,
                },
                max_output,
            )
            .map_err(|error| ("extraction_failed".into(), error.to_string()))?
            .ok_or_else(|| extract_output_error(canonical::output_limit(), *charts))?,
        );
        let exit = extraction_exit(snapshot.status());
        canonical::write_snapshot_stdout(&mut snapshot, max_output)
            .map_err(|error| extract_output_error(error, *charts))?;
        return Ok(CommandOutput::Written(exit));
    }
    if let Command::Sheets {
        exclude_hidden,
        name_contains,
        expected_file_hash,
        page_size,
        continuation,
        ..
    } = &cli.command
    {
        let page = page_size.map(|page_size| SheetInventoryPageRequest {
            page_size,
            continuation: continuation.as_deref(),
        });
        if let Some(page) = &page {
            Limits::check(
                "response items",
                page.page_size.get(),
                limits.max_response_items,
            )
            .map_err(|error| ("invalid_limit".into(), error.to_string()))?;
        }
        let inventory = if let Some(password) = &password {
            let workbook = ManuallyDrop::new(
                untack_core::password::extract_path(file, password, &limits)
                    .map_err(|error| ("extraction_failed".into(), error.to_string()))?,
            );
            SheetInventory::from(&*workbook)
        } else {
            let snapshot = ManuallyDrop::new(
                extract_sheet_inventory_path_with_format(file, &limits, cli.input_format)
                    .map_err(|error| ("extraction_failed".into(), error.to_string()))?,
            );
            snapshot.summary()
        };
        check_expected_file_hash(&inventory.file_hash, expected_file_hash.as_ref())?;
        let exit = extraction_exit(inventory.extraction_status);
        let (bytes, status) = query::sheet_inventory_json_with_name(
            inventory,
            !exclude_hidden,
            max_output,
            page,
            name_contains.as_deref(),
        )
        .map_err(|error| (error.code, error.message))?;
        let exit = if exit == 0 && status == ResponseStatus::Truncated {
            2
        } else {
            exit
        };
        return Ok(CommandOutput::Bytes(bytes, exit));
    }
    if password.is_none()
        && let Command::Read {
            file,
            sheet,
            range: Some(range),
            cells_only,
            output,
            ..
        } = cli.command
    {
        let snapshot = ManuallyDrop::new(
            extract_range_read_path_with_format(
                file,
                &range,
                cells_only,
                &limits,
                cli.input_format,
            )
            .map_err(|error| ("extraction_failed".into(), error.to_string()))?,
        );
        let selector = sheet.selector().expect("read requires a sheet selector");
        return query_output(
            snapshot.read(selector, output.into_options(), &limits),
            max_output,
        );
    }

    let content_workbook: ManuallyDrop<_>;
    let evidence_workbook: ManuallyDrop<_>;
    let options = ExtractOptions {
        include_charts: matches!(
            &cli.command,
            Command::Extract { charts: true, .. }
                | Command::Inspect { charts: true, .. }
                | Command::Charts { .. }
        ),
    };
    let export_options = match &cli.command {
        Command::Export { recover_sheets, .. } => Some(OpenOptions {
            recover_sheets: *recover_sheets,
            ..OpenOptions::default()
        }),
        _ => None,
    };
    let workbook = if let Some(format) = cli.input_format {
        evidence_workbook = ManuallyDrop::new(
            extract_delimited_path(file, &limits, format)
                .map_err(|error| ("extraction_failed".into(), error.to_string()))?,
        );
        &evidence_workbook
    } else if let Some(password) = &password {
        let result = if let Some(options) = export_options {
            untack_core::password::extract_saved_values_path_with_options(
                file, password, &limits, options,
            )
        } else {
            untack_core::password::extract_path_with_options(file, password, &limits, options)
        };
        evidence_workbook = ManuallyDrop::new(
            result.map_err(|error| ("extraction_failed".into(), error.to_string()))?,
        );
        &evidence_workbook
    } else if let Some(options) = export_options {
        content_workbook = ManuallyDrop::new(
            untack_core::content::extract_saved_values_path_with_options(file, &limits, options)
                .map_err(|error| ("extraction_failed".into(), error.to_string()))?,
        );
        content_workbook.workbook()
    } else {
        let result = if let Command::Chunks { with_context, .. } = &cli.command {
            extract_chunk_source(file, &limits, *with_context)
        } else {
            extract_path_with_options(file, &limits, options)
        };
        evidence_workbook = ManuallyDrop::new(
            result.map_err(|error| ("extraction_failed".into(), error.to_string()))?,
        );
        &evidence_workbook
    };
    let extraction_exit = extraction_exit(workbook.extraction_status);
    let response = match cli.command {
        Command::Chunks {
            file,
            sheet,
            range,
            exclude_hidden,
            include_pictures,
            with_context,
            chunk_bytes,
            page_size,
            continuation,
            expected_file_hash,
            output,
            ..
        } => {
            check_expected_file_hash(&workbook.source.sha256, expected_file_hash.as_ref())?;
            let page_request = page_size.map(|page_size| ChunkPageRequest {
                page_size,
                continuation: continuation.as_deref(),
            });
            let selected = sheet_id(workbook, &sheet)
                .map_err(|error| chunk_sheet_error(workbook, &limits, page_request, error))?;
            let chunk_limits = Limits {
                max_output_bytes: max_output,
                ..limits
            };
            let options = chunks::ChunkOptions {
                include_pictures,
                with_context,
            };
            let selection = ChunkSelection {
                sheet_id: selected,
                range,
                include_hidden: !exclude_hidden,
                chunk_bytes,
            };
            if let Some(request) = page_request {
                let page = chunks::ChunkPager::new(workbook)
                    .page_with_options(selection, request, &chunk_limits, options)
                    .map_err(chunk_page_error)?;
                let exit = match (extraction_exit, page.response_status) {
                    (0, ResponseStatus::Truncated) => 2,
                    (exit, _) => exit,
                };
                return Ok(CommandOutput::Bytes(page.bytes, exit));
            }
            let document = chunks::jsonl_with_options(workbook, selection, &chunk_limits, options)
                .map_err(|error| {
                    if error.is_output_limit() {
                        (
                            "output_limit".into(),
                            format!("{error}. Retry with --page-size N and omit --output."),
                        )
                    } else {
                        ("chunk_failed".into(), error.to_string())
                    }
                })?;
            let bytes = if let Some(path) = output {
                output::save_document(
                    &file,
                    &path,
                    &document,
                    "jsonl",
                    workbook.extraction_status,
                    &workbook.source.sha256,
                    max_output,
                )?
            } else {
                document
            };
            return Ok(CommandOutput::Bytes(bytes, extraction_exit));
        }
        Command::Images {
            file,
            sheet,
            images,
            expected_file_hash,
            output_dir,
            exclude_hidden,
            ..
        } => {
            check_expected_file_hash(&workbook.source.sha256, expected_file_hash.as_ref())?;
            let selected = query::select_images(
                workbook,
                sheet_id(workbook, &sheet)?,
                &images,
                !exclude_hidden,
                &limits,
            )
            .map_err(|error| (error.code, error.message))?;
            let save = output_dir.as_deref().map(|directory| images::Save {
                file: &file,
                password: password.as_deref(),
                directory,
                limits: &limits,
            });
            let (bytes, save_failed) =
                images::run(workbook, selected, !exclude_hidden, save, max_output)?;
            let exit = match (extraction_exit, save_failed) {
                (0, true) => 2,
                (exit, _) => exit,
            };
            return Ok(CommandOutput::Bytes(bytes, exit));
        }
        Command::Export {
            file,
            sheet,
            expected_file_hash,
            exclude_hidden,
            recover_sheets,
            output,
            ..
        } => {
            check_expected_file_hash(&workbook.source.sha256, expected_file_hash.as_ref())?;
            let selected = sheet_id(&workbook, &sheet)?;
            let export_limits = Limits {
                max_output_bytes: max_output,
                ..limits.clone()
            };
            let document = if recover_sheets {
                let recovered = if exclude_hidden {
                    export::markdown_visible_with_sheet_diagnostics(
                        workbook,
                        selected,
                        &export_limits,
                    )
                } else {
                    export::markdown_with_sheet_diagnostics(workbook, selected, &export_limits)
                };
                recovered.map_err(|error| {
                    let code = if matches!(error, MarkdownRecoveryError::HiddenSheet) {
                        "hidden_sheet_excluded"
                    } else {
                        "export_failed"
                    };
                    (code.into(), error.to_string())
                })?
            } else if exclude_hidden {
                untack_core::export::markdown_visible(workbook, selected, &export_limits).map_err(
                    |error| {
                        let code = match error {
                            untack_core::export::VisibleExportError::HiddenSheet => {
                                "hidden_sheet_excluded"
                            }
                            _ => "export_failed",
                        };
                        (code.into(), error.to_string())
                    },
                )?
            } else {
                untack_core::export::markdown(workbook, selected, &export_limits)
                    .map_err(|error| ("export_failed".into(), error.to_string()))?
            };
            let bytes = if let Some(path) = output {
                output::save_document(
                    &file,
                    &path,
                    document.as_bytes(),
                    "markdown",
                    workbook.extraction_status,
                    &workbook.source.sha256,
                    max_output,
                )?
            } else {
                document.into_bytes()
            };
            return Ok(CommandOutput::Bytes(bytes, extraction_exit));
        }
        Command::View { .. } => unreachable!("view was normalized to HTML read-table"),
        Command::Session(_) => unreachable!("session uses streaming dispatch"),
        Command::Sheets { .. } => unreachable!("handled by sheet inventory dispatch"),
        Command::Charts { output, sheet, .. } => {
            query::charts(workbook, &output.into_options(), sheet.selector(), &limits)
        }
        Command::FormulaCaches {
            output,
            sheet,
            state,
            ..
        } => query::formula_caches(
            workbook,
            &output.into_options(),
            sheet.selector(),
            state.map(Into::into),
            &limits,
        ),
        Command::Links {
            output,
            sheet,
            query,
            ..
        } => query::links(
            workbook,
            &output.into_options(),
            sheet.selector(),
            query.as_deref(),
            &limits,
        ),
        Command::Inspect {
            output,
            preview_cells,
            charts,
            kinds,
            sheet,
            ..
        } => query::inspect_selected(
            workbook,
            &InspectRequest {
                options: output.into_options(),
                preview_cells,
            },
            sheet.selector(),
            &limits,
            charts,
            kinds.iter().map(String::as_str),
        ),
        Command::Find {
            output,
            query,
            sheet,
            range,
            ignore_case,
            normalize_nfc,
            calendar_dates,
            formulas,
            annotations,
            context,
            ..
        } => {
            let (sheet, exact_id) = sheet.into_query_parts();
            let request = FindRequest {
                options: output.into_options(),
                query,
                sheet,
                case_sensitive: !ignore_case,
                include_formulas: formulas,
                context_radius: context,
            };
            let selector = request.sheet.as_deref().map(|name| {
                if exact_id {
                    query::SheetSelector::Id(name)
                } else {
                    query::SheetSelector::NameOrId(name)
                }
            });
            if let Some(range) = range {
                query::find_in_range_with_options(
                    workbook,
                    &request,
                    &limits,
                    selector.expect("find range requires a sheet selector"),
                    range,
                    query::FindRangeOptions {
                        include_annotations: annotations,
                        normalize_nfc,
                        calendar_dates,
                    },
                )
            } else if calendar_dates {
                query::find_with_calendar_dates(
                    workbook,
                    &request,
                    &limits,
                    selector,
                    annotations,
                    normalize_nfc,
                )
            } else if normalize_nfc {
                query::find_with_nfc(&workbook, &request, &limits, selector, annotations)
            } else if annotations {
                query::find_with_annotations(&workbook, &request, &limits, selector)
            } else if exact_id {
                query::find_by_sheet_id(&workbook, &request, &limits)
            } else {
                query::find(&workbook, &request, &limits)
            }
        }
        Command::Read {
            cells_only,
            output,
            sheet,
            range,
            defined_name,
            ..
        } => {
            let options = output.into_options();
            let range = if let Some(range) = range {
                CellRange::parse_selection(&range)
                    .map_err(|error| ("invalid_range".into(), error.to_string()))?
            } else {
                query::validate_query_input(workbook, &options, &limits)
                    .map_err(|error| (error.code, error.message))?;
                let (_, range) = query::resolve_defined_name_range(
                    workbook,
                    sheet.selector().expect("read requires a sheet selector"),
                    defined_name
                        .as_deref()
                        .expect("read requires a range or defined name"),
                    options.include_hidden,
                )
                .map_err(|error| (error.code, error.message))?;
                range
            };
            let (sheet, exact_id) = sheet.into_query_parts();
            let request = ReadRequest {
                cells_only,
                options,
                sheet: sheet.expect("read requires a sheet selector"),
                range,
            };
            if exact_id {
                query::read_by_sheet_id(&workbook, &request, &limits)
            } else {
                query::read(&workbook, &request, &limits)
            }
        }
        Command::Extract { charts, .. } => {
            canonical::write_stdout(workbook, max_output)
                .map_err(|error| extract_output_error(error, charts))?;
            return Ok(CommandOutput::Written(extraction_exit));
        }
        Command::Tables {
            sheet,
            expected_file_hash,
            max_scanned_cells,
            max_candidates,
            max_label_bytes,
            nearby_rows,
            ..
        } => {
            check_expected_file_hash(&workbook.source.sha256, expected_file_hash.as_ref())?;
            let sheet_id = sheet_id(&workbook, &sheet)?;
            if max_scanned_cells as u64 > limits.max_cells
                || max_candidates as u64 > limits.max_response_items
                || max_label_bytes as u64 > limits.max_string_bytes
            {
                return Err((
                    "invalid_limit".into(),
                    "table scan/candidate/label limits exceed configured ceilings".into(),
                ));
            }
            let options = TableOptions {
                sheet_id: sheet_id.map(str::to_owned),
                max_scanned_cells,
                max_candidates,
                max_label_bytes,
                max_output_bytes: usize::try_from(max_output).map_err(|_| {
                    (
                        "invalid_limit".into(),
                        "output budget exceeds platform index range".into(),
                    )
                })?,
                nearby_rows,
            };
            let result = tables::suggest_tables(&workbook, &options)
                .map_err(|error| ("table_request_failed".into(), error.to_string()))?;
            let bytes = query::bounded_json(&result, max_output)
                .map_err(|error| (error.code, error.message))?;
            return Ok(CommandOutput::Bytes(bytes, extraction_exit));
        }
        Command::ReadTable {
            file,
            sheet,
            range,
            defined_name,
            expected_file_hash,
            format,
            formula_view,
            output,
            max_rows,
            max_columns,
            max_cell_bytes,
            ..
        } => {
            check_expected_file_hash(&workbook.source.sha256, expected_file_hash.as_ref())?;
            let formula_view = FormulaView::from(formula_view);
            let (sheet_id, range) = if let Some(range) = range {
                let sheet_id =
                    sheet_id(workbook, &sheet)?.expect("read-table requires a sheet selector");
                let range = CellRange::parse_selection(&range)
                    .map_err(|error| ("invalid_range".into(), error.to_string()))?;
                (sheet_id, range)
            } else {
                query::resolve_defined_name_range(
                    workbook,
                    sheet
                        .selector()
                        .expect("read-table requires a sheet selector"),
                    defined_name
                        .as_deref()
                        .expect("read-table requires a range or defined name"),
                    true,
                )
                .map_err(|error| (error.code, error.message))?
            };
            if max_cell_bytes as u64 > limits.max_string_bytes {
                return Err((
                    "invalid_limit".into(),
                    match format {
                        TableFormat::Markdown => {
                            "Markdown cell limit exceeds configured string ceiling"
                        }
                        TableFormat::Html => "HTML cell limit exceeds configured string ceiling",
                    }
                    .into(),
                ));
            }
            let markdown_limits = MarkdownLimits {
                max_rows,
                max_columns,
                max_cell_bytes,
                max_output_bytes: usize::try_from(max_output).map_err(|_| {
                    (
                        "invalid_limit".into(),
                        "output budget exceeds platform index range".into(),
                    )
                })?,
            };
            if let Some(path) = output {
                let result = match format {
                    TableFormat::Markdown => tables::export_table_document(
                        &workbook,
                        sheet_id,
                        range,
                        &markdown_limits,
                        formula_view,
                    ),
                    TableFormat::Html => tables::export_table_html_document(
                        &workbook,
                        sheet_id,
                        range,
                        &markdown_limits,
                        formula_view,
                    ),
                }
                .map_err(|error| ("table_request_failed".into(), error.to_string()))?;
                let bytes = output::save_table(
                    &file,
                    &path,
                    &result,
                    match format {
                        TableFormat::Markdown => "markdown",
                        TableFormat::Html => "html",
                    },
                    formula_view,
                    max_output,
                )?;
                return Ok(CommandOutput::Bytes(bytes, extraction_exit));
            }
            let bytes = match format {
                TableFormat::Markdown => {
                    let result = tables::read_table_with_formula_view(
                        &workbook,
                        sheet_id,
                        range,
                        &markdown_limits,
                        formula_view,
                    )
                    .map_err(|error| ("table_request_failed".into(), error.to_string()))?;
                    query::bounded_json(&result, max_output)
                        .map_err(|error| (error.code, error.message))?
                }
                TableFormat::Html => {
                    let result = tables::read_table_html_with_formula_view(
                        &workbook,
                        sheet_id,
                        range,
                        &markdown_limits,
                        formula_view,
                    )
                    .map_err(|error| ("table_request_failed".into(), error.to_string()))?;
                    query::bounded_json(&result, max_output)
                        .map_err(|error| (error.code, error.message))?
                }
            };
            return Ok(CommandOutput::Bytes(bytes, extraction_exit));
        }
    };
    query_output(response, max_output)
}

fn query_output(
    response: Result<query::QueryResponse, query::QueryError>,
    max_output: u64,
) -> Result<CommandOutput, (String, String)> {
    let response = response.map_err(|error| (error.code, error.message))?;
    let extraction_exit = extraction_exit(response.extraction_status);
    let exit = if extraction_exit == 0 && response.response_status == ResponseStatus::Truncated {
        2
    } else {
        extraction_exit
    };
    let bytes =
        query::bounded_json(&response, max_output).map_err(|error| (error.code, error.message))?;
    Ok(CommandOutput::Bytes(bytes, exit))
}

fn sheet_id<'a>(
    workbook: &'a Workbook,
    selection: &SheetArgs,
) -> Result<Option<&'a str>, (String, String)> {
    selection
        .selector()
        .map(|selector| selector.resolve(workbook).map(|sheet| sheet.id.as_str()))
        .transpose()
        .map_err(|error| (error.code, error.message))
}

pub(crate) fn chunk_sheet_error(
    workbook: &Workbook,
    limits: &Limits,
    request: Option<ChunkPageRequest<'_>>,
    error: (String, String),
) -> (String, String) {
    if let Some(request) = request
        && request.page_size.get() <= limits.max_response_items
        && let Err(changed @ ChunkPageError::ChangedInput) =
            request.check_input(&workbook.source.sha256)
    {
        return chunk_page_error(changed);
    }
    error
}

pub(crate) fn chunk_page_error(error: ChunkPageError) -> (String, String) {
    let code = match &error {
        ChunkPageError::InvalidContinuation(_) => "invalid_continuation",
        ChunkPageError::ChangedInput => "changed_input",
        ChunkPageError::ChangedRequest => "changed_request",
        ChunkPageError::IndexOverflow | ChunkPageError::OutputLimit(_) => "output_limit",
        ChunkPageError::PageSizeLimit(_) => "invalid_limit",
        ChunkPageError::Chunk(ChunkError::RangeRequiresSheet) => {
            return (
                "invalid_request".into(),
                "chunk range requires sheet_id".into(),
            );
        }
        ChunkPageError::Chunk(_) => "chunk_failed",
    };
    (code.into(), error.to_string())
}
