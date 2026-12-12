//! BIFF4W embeds complete original BIFF4 streams; other workspaces retain layout
//! metadata only. OpenOffice Excel File Format §§2.1.4,5.8,10.1,10.4–5.
use super::*;

pub(super) fn parse(
    records: &[Record<'_>],
    streams: &WorkbookStreams<'_>,
    source: SourceFile,
    version: Version,
    budget: &mut Budget<'_>,
    external_reference_base: usize,
) -> Result<Workbook, PackageError> {
    let stream_name = streams.stream_name;
    let end = substream_end(records, 0)?;
    if end + 1 != records.len() {
        return Err(malformed("records follow older workspace EOF"));
    }
    let first_header = records.iter().position(|r| r.id == 0x8f).unwrap_or(end);
    let global = &records[1..first_header];
    let codepage = CodePage(
        global
            .iter()
            .find(|r| r.id == 0x42)
            .map(|r| read_u16(r.data, 0))
            .transpose()?
            .unwrap_or(0),
    );
    let mut workbook = Workbook::new(
        source,
        DetectedFormat::BiffSpreadsheet,
        ExtractorInfo {
            name: env!("CARGO_PKG_NAME").into(),
            version: crate::EXTRACTOR_VERSION.into(),
            backend: "sparse-legacy-records".into(),
            backend_version: "1".into(),
        },
    );
    workbook.format_version = Some(if version == Version::Four && first_header != end {
        "BIFF4W embedded workbook".into()
    } else {
        format!("{} external workspace", version.label())
    });
    workbook.extraction_status = ExtractionStatus::Partial;
    let mut inherited_date = None;
    for record in global.iter().filter(|r| r.id == 0x22) {
        exact(record.data, 2, "workspace DATEMODE")?;
        inherited_date = Some(match read_u16(record.data, 0)? {
            0 => DateSystem::Excel1900,
            1 => DateSystem::Excel1904,
            _ => return Err(malformed("invalid workspace date system")),
        });
    }
    workbook.date_system = inherited_date.unwrap_or(DateSystem::Excel1900);
    for record in global {
        budget.metadata_item()?;
        let message = format!(
            "Workspace record 0x{:04x} at original stream byte {}; raw_hex={}",
            record.id,
            record.offset,
            budget.hex(record.data)?
        );
        budget.text(&message)?;
        let mut d = Diagnostic::new("legacy_workspace_record_source", Severity::Info, message);
        d.part = Some(stream_name.into());
        workbook.diagnostics.push(d);
    }
    if first_header == end {
        let mut links = links::extract(
            global,
            stream_name,
            version,
            codepage,
            links::Scope {
                sheet_names: &[],
                current_sheet: None,
                reference_base: external_reference_base,
            },
            &mut workbook.diagnostics,
            budget,
        )?;
        workbook.external_references.append(&mut links.references);
        let mut coverage = FeatureCoverage::new("workspace_structure", CoverageStatus::Extracted);
        coverage.detail=Some("External workspace arrangement and original records retained; this stream contains no embedded worksheet substreams and does not create cells or open linked workbooks".into());
        workbook.coverage.push(coverage);
        return Ok(workbook);
    }
    if version != Version::Four {
        return Err(malformed("embedded SHEETHDR workspace requires BIFF4W"));
    }
    let offsets = global.iter().filter(|r| r.id == 0x8e).collect::<Vec<_>>();
    if offsets.len() != 1
        || offsets[0].data.len() != 4
        || read_u32(offsets[0].data, 0)? as usize != records[first_header].offset
    {
        return Err(malformed(
            "BIFF4W SHEETSOFFSET does not select first SHEETHDR",
        ));
    }
    let mut index = first_header;
    let mut next_format = 65_536u32;
    let mut observed_date = None;
    let mut mixed_dates = false;
    while index < end {
        budget.time()?;
        budget.metadata_item()?;
        Limits::check(
            "sheets",
            workbook.sheets.len() as u64 + 1,
            budget.limits.max_sheets,
        )?;
        let header = records[index];
        if header.id != 0x8f {
            return Err(malformed("BIFF4W sheet chain does not select SHEETHDR"));
        }
        let length = read_u32(header.data, 0)? as usize;
        let (name, name_end) = codepage.counted(header.data, 4, false, budget)?;
        exact(header.data, name_end, "BIFF4W SHEETHDR")?;
        let begin = index + 1;
        let bof = *records
            .get(begin)
            .ok_or_else(|| malformed("BIFF4W SHEETHDR has no BOF"))?;
        if bof.id != 0x409 || !matches!(read_u16(bof.data, 2)?, 0x10 | 0x20 | 0x40) {
            return Err(malformed(
                "BIFF4W sheet is not a BIFF4 worksheet/chart/macro substream",
            ));
        }
        let sheet_end = substream_end(records, begin)?;
        let byte_end = records[sheet_end].byte_range().end;
        if bof.offset.checked_add(length) != Some(byte_end) {
            return Err(malformed(
                "BIFF4W SHEETHDR length disagrees with original substream EOF",
            ));
        }
        let mut child = parse_records(
            &records[begin..=sheet_end],
            streams,
            workbook.source.clone(),
            budget,
            Some((&name, codepage)),
            external_reference_base + workbook.external_references.len(),
        )?;
        if child.sheets.len() != 1 {
            return Err(malformed(
                "BIFF4W embedded stream did not contain one sheet",
            ));
        }
        let sheet_id = format!("sheet{}", workbook.sheets.len() + 1);
        // A BIFF4W child has its own worksheet-local DATEMODE. Its absence
        // inherits the workspace setting, or the BIFF default if neither is
        // stored. Preserve conflicting effective modes instead of assigning
        // one sheet's date epoch to another sheet's numeric saved results.
        let mut depth = 0usize;
        let mut explicit_date = false;
        for record in &records[begin..=sheet_end] {
            if is_bof(record.id) {
                depth += 1;
            }
            if depth == 1 && record.id == 0x22 {
                explicit_date = true;
            }
            if record.id == 0x0a {
                depth -= 1;
            }
        }
        let effective_date = if explicit_date {
            child.date_system
        } else {
            inherited_date.unwrap_or(DateSystem::Excel1900)
        };
        if observed_date.is_some_and(|previous| previous != effective_date) {
            mixed_dates = true;
        }
        observed_date.get_or_insert(effective_date);
        let message = format!(
            "Embedded {sheet_id} effective date system is {effective_date:?}; origin={}",
            if explicit_date {
                "worksheet DATEMODE"
            } else if inherited_date.is_some() {
                "workspace DATEMODE"
            } else {
                "BIFF default"
            }
        );
        budget.text(&message)?;
        child.diagnostics.push(Diagnostic::new(
            "legacy_workspace_sheet_date_system",
            Severity::Info,
            message,
        ));
        let mut depth = 0usize;
        for record in &records[begin..=sheet_end] {
            if is_bof(record.id) {
                depth += 1;
            }
            if record.id == 10 {
                depth -= 1;
            }
            if depth != 1 || !matches!(record.id, 0x001e | 0x041e) {
                continue;
            }
            budget.metadata_item()?;
            let message = format!(
                "Embedded {sheet_id} local FORMAT at original stream byte {}; raw_hex={}",
                record.offset,
                budget.hex(record.data)?
            );
            budget.text(&message)?;
            let mut diagnostic = Diagnostic::new(
                "legacy_workspace_local_format_source",
                Severity::Info,
                message,
            );
            diagnostic.part = Some(stream_name.into());
            child.diagnostics.push(diagnostic);
        }
        let xf_base = workbook.styles.cell_formats.len() as u32;
        let mut formats = BTreeMap::new();
        for format in &mut child.styles.number_formats {
            let old = format.id;
            format.id = next_format;
            next_format = next_format
                .checked_add(1)
                .ok_or_else(|| malformed("BIFF4W format index overflow"))?;
            formats.insert(old, format.id);
        }
        for format in &mut child.styles.cell_formats {
            format
                .attributes
                .insert("binary_workspace_sheet_id".into(), sheet_id.clone());
            format
                .attributes
                .insert("binary_local_xf_index".into(), format.index.to_string());
            if let Some(id) = format.number_format_id {
                format
                    .attributes
                    .insert("binary_local_number_format_id".into(), id.to_string());
                format.number_format_id = Some(*formats.get(&id).unwrap_or(&id));
            }
            format.index += xf_base;
            format.xf_id = format.xf_id.map(|id| id + xf_base);
        }
        let mut sheet = child.sheets.remove(0);
        sheet.id = sheet_id.clone();
        sheet.order = workbook.sheets.len() as u32;
        for row in &mut sheet.rows {
            if let Some(id) = row.style_index {
                row.attributes
                    .insert("binary_local_xf_index".into(), id.to_string());
            }
            row.style_index = row.style_index.map(|id| id + xf_base);
        }
        for column in &mut sheet.columns {
            if let Some(id) = column.style_index {
                column
                    .attributes
                    .insert("binary_local_xf_index".into(), id.to_string());
            }
            column.style_index = column.style_index.map(|id| id + xf_base);
        }
        for cell in &mut sheet.cells {
            if let Some(style) = &mut cell.style {
                style.style_index = style.style_index.map(|id| id + xf_base);
                style.xf_id = style.xf_id.map(|id| id + xf_base);
                if let Some(id) = style.number_format_id {
                    style.number_format_id = Some(*formats.get(&id).unwrap_or(&id));
                }
            }
            for d in &mut cell.derived {
                for source in &mut d.provenance.sources {
                    source.sheet_id = sheet_id.clone();
                }
            }
            if let Some(d) = cell
                .formula
                .as_mut()
                .and_then(|f| f.derived_expression.as_mut())
            {
                for source in &mut d.provenance.sources {
                    source.sheet_id = sheet_id.clone();
                }
            }
        }
        for name in &mut child.defined_names {
            name.attributes.insert(
                "binary_name_scope_origin".into(),
                "Worksheet-contained BIFF4W NAME".into(),
            );
            name.scope = NameScope::Sheet {
                sheet_id: sheet_id.clone(),
            };
        }
        for diagnostic in child
            .diagnostics
            .iter_mut()
            .chain(sheet.diagnostics.iter_mut())
        {
            if let Some(source) = &mut diagnostic.source {
                source.sheet_id = sheet_id.clone();
            }
        }
        workbook
            .styles
            .cell_formats
            .append(&mut child.styles.cell_formats);
        workbook
            .styles
            .number_formats
            .append(&mut child.styles.number_formats);
        workbook.defined_names.append(&mut child.defined_names);
        workbook
            .external_references
            .append(&mut child.external_references);
        workbook.diagnostics.append(&mut child.diagnostics);
        for mut coverage in child.coverage {
            for id in &mut coverage.sheet_ids {
                *id = sheet_id.clone();
            }
            if let Some(previous) = workbook
                .coverage
                .iter_mut()
                .find(|item| item.feature == coverage.feature)
            {
                if coverage.status == CoverageStatus::PresentButUnsupported
                    || (coverage.status == CoverageStatus::Extracted
                        && matches!(
                            previous.status,
                            CoverageStatus::NotPresent | CoverageStatus::Unverified
                        ))
                {
                    previous.status = coverage.status;
                }
                let detail = "Metadata combined from embedded BIFF4 worksheet streams; per-sheet values and original binary records remain separate";
                budget.text(detail)?;
                previous.detail = Some(detail.into());
                for id in coverage.sheet_ids {
                    if !previous.sheet_ids.contains(&id) {
                        previous.sheet_ids.push(id);
                    }
                }
            } else {
                workbook.coverage.push(coverage);
            }
        }
        let message = format!(
            "BIFF4W SHEETHDR at byte {}, embedded BOF {}, length {length}; raw_hex={}",
            header.offset,
            bof.offset,
            budget.hex(header.data)?
        );
        budget.text(&message)?;
        let mut d = Diagnostic::new("legacy_workspace_sheet_source", Severity::Info, message);
        d.part = Some(stream_name.into());
        sheet.diagnostics.push(d);
        workbook.sheets.push(sheet);
        index = sheet_end + 1;
    }
    workbook.date_system = if mixed_dates {
        DateSystem::Unknown
    } else {
        observed_date.unwrap_or(workbook.date_system)
    };
    if mixed_dates {
        workbook.diagnostics.push(Diagnostic::new("legacy_workspace_mixed_date_systems", Severity::Warning, "Embedded worksheets use different date systems. Workbook date_system is unknown; each effective worksheet date system is retained in diagnostics and numeric saved values remain unchanged."));
    }
    let mut coverage = FeatureCoverage::new("workspace_structure", CoverageStatus::Extracted);
    coverage.detail = Some(format!(
        "{} embedded BIFF4 sheets validated against original SHEETSOFFSET/SHEETHDR boundaries. Local style indices are mapped into workbook-wide indices with original indices retained on each XF; original cell records keep absolute stream offsets",
        workbook.sheets.len()
    ));
    workbook.coverage.push(coverage);
    Ok(workbook)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(id: u16, data: &[u8]) -> Vec<u8> {
        [
            id.to_le_bytes().as_slice(),
            (data.len() as u16).to_le_bytes().as_slice(),
            data,
        ]
        .concat()
    }
    fn source() -> SourceFile {
        SourceFile {
            sha256: FileHash::parse(&"00".repeat(32)).unwrap(),
            size_bytes: 0,
            file_name: None,
        }
    }
    fn parse(bytes: &[u8], limits: &Limits) -> Result<Workbook, PackageError> {
        parse_stream(bytes, "raw-biff", source(), limits, Instant::now())
    }
    fn child(format: &str, date: Option<u16>) -> Vec<u8> {
        let mut name = vec![0, 0, 0, 4, 3, 0];
        name.extend(b"Rate");
        name.extend([0x1e, 7, 0]);
        let mut tokens = vec![0x23, 1, 0];
        tokens.extend([0; 8]);
        let mut formula = vec![0, 0, 1, 0, 0, 0];
        formula.extend(9f64.to_le_bytes());
        formula.extend([0, 0]);
        formula.extend((tokens.len() as u16).to_le_bytes());
        formula.extend(tokens);
        let mut number = vec![0; 6];
        number.extend(45_000f64.to_le_bytes());
        [
            rec(0x409, &[0, 0, 0x10, 0, 0, 0]),
            date.map_or_else(Vec::new, |mode| rec(0x22, &mode.to_le_bytes())),
            rec(0x1e, &[&[format.len() as u8], format.as_bytes()].concat()),
            rec(0x443, &[0; 12]),
            rec(0x208, &[0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0x80, 0, 0, 0]),
            rec(0x7d, &[0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0]),
            rec(0x18, &name),
            rec(0x203, &number),
            rec(0x406, &formula),
            rec(10, &[]),
        ]
        .concat()
    }
    fn workspace(children: Vec<(&str, Vec<u8>)>, date: Option<u16>) -> Vec<u8> {
        let mut bytes = rec(0x409, &[0, 0, 0, 1, 0, 0]);
        bytes.extend(rec(0x42, &1252u16.to_le_bytes()));
        if let Some(date) = date {
            bytes.extend(rec(0x22, &date.to_le_bytes()));
        }
        let offset_at = bytes.len() + 4;
        bytes.extend(rec(0x8e, &[0; 4]));
        // BIFF4W BOUNDSHEET names are also understood by independent xlrd.
        for (name, _) in &children {
            bytes.extend(rec(0x85, &[&[name.len() as u8], name.as_bytes()].concat()));
        }
        let first_header = bytes.len() as u32;
        bytes[offset_at..offset_at + 4].copy_from_slice(&first_header.to_le_bytes());
        for (name, child) in children {
            let mut header = (child.len() as u32).to_le_bytes().to_vec();
            header.push(name.len() as u8);
            header.extend(name.as_bytes());
            bytes.extend(rec(0x8f, &header));
            bytes.extend(child);
        }
        bytes.extend(rec(10, &[]));
        bytes
    }

    #[test]
    fn embedded_workbook_keeps_sheet_name_scope_local_styles_and_original_offsets() {
        let bytes = workspace(
            vec![
                ("North", child("0.0", None)),
                ("South", child("0.00", None)),
            ],
            Some(1),
        );
        let workbook = parse(&bytes, &Limits::default()).unwrap();
        assert_eq!(
            workbook
                .sheets
                .iter()
                .map(|sheet| sheet.name.as_str())
                .collect::<Vec<_>>(),
            ["North", "South"]
        );
        assert_eq!(workbook.date_system, DateSystem::Excel1904);
        for (index, sheet) in workbook.sheets.iter().enumerate() {
            assert_eq!(sheet.cells.len(), 2);
            let style = sheet.cells[0].style.as_ref().unwrap();
            assert_eq!(style.style_index, Some(index as u32));
            assert_eq!(sheet.rows[0].style_index, Some(index as u32));
            assert_eq!(sheet.columns[0].style_index, Some(index as u32));
            assert_eq!(style.number_format_id, Some(65_536 + index as u32));
            let format = &workbook.styles.cell_formats[index];
            assert_eq!(format.attributes["binary_local_xf_index"], "0");
            assert_eq!(format.attributes["binary_local_number_format_id"], "0");
            assert_eq!(
                workbook.defined_names[index].scope,
                NameScope::Sheet {
                    sheet_id: sheet.id.clone()
                }
            );
            let formula = sheet.cells[1].formula.as_ref().unwrap();
            assert_eq!(
                formula.derived_expression_text(),
                Some(format!("'{}'!Rate", sheet.name).as_str())
            );
            assert_eq!(formula.cache.value, Some(CellValue::Number(9.0)));
            assert!(formula.text.is_empty());
            assert_eq!(
                formula
                    .derived_expression
                    .as_ref()
                    .unwrap()
                    .provenance
                    .sources[0]
                    .sheet_id,
                sheet.id
            );
            for cell in &sheet.cells {
                let source = cell.binary_source.as_ref().unwrap();
                let raw = hex::decode(&source.raw_hex).unwrap();
                assert_eq!(
                    &bytes[source.offset as usize..source.offset as usize + raw.len()],
                    raw
                );
            }
        }
        assert_eq!(workbook.styles.number_formats[0].format_code, "0.0");
        assert_eq!(workbook.styles.number_formats[1].format_code, "0.00");
        assert_eq!(
            workbook
                .diagnostics
                .iter()
                .filter(|d| d.code == "legacy_workspace_local_format_source")
                .count(),
            2
        );
    }

    #[test]
    fn mixed_child_date_systems_keep_numeric_caches_and_report_unknown_epoch() {
        let bytes = workspace(
            vec![
                ("North", child("0.0", None)),
                ("South", child("0.00", Some(0))),
            ],
            Some(1),
        );
        let workbook = parse(&bytes, &Limits::default()).unwrap();
        assert_eq!(workbook.date_system, DateSystem::Unknown);
        assert!(
            workbook
                .diagnostics
                .iter()
                .any(|d| d.code == "legacy_workspace_mixed_date_systems")
        );
        for sheet in &workbook.sheets {
            assert_eq!(
                sheet.cells[0].stored.value,
                Some(CellValue::Number(45_000.0))
            );
            assert_eq!(
                sheet.cells[1].formula.as_ref().unwrap().cache.value,
                Some(CellValue::Number(9.0))
            );
        }
    }

    #[test]
    fn nested_chart_metadata_cannot_replace_worksheet_date_names_or_styles() {
        let mut worksheet = child("0.0", Some(1));
        worksheet.truncate(worksheet.len() - 4);
        let mut chart = child("chart-format", Some(0));
        chart[6] = 0x20;
        worksheet.extend(chart);
        worksheet.extend(rec(10, &[]));
        let workbook = parse(
            &workspace(vec![("North", worksheet)], None),
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(workbook.date_system, DateSystem::Excel1904);
        assert_eq!(workbook.styles.cell_formats.len(), 1);
        assert_eq!(workbook.styles.number_formats.len(), 1);
        assert_eq!(workbook.styles.number_formats[0].format_code, "0.0");
        assert_eq!(workbook.defined_names.len(), 1);
        assert_eq!(workbook.sheets[0].cells.len(), 2);
        assert!(
            workbook.sheets[0]
                .diagnostics
                .iter()
                .any(|d| d.code == "legacy_nested_substream_source")
        );
    }

    #[test]
    fn embedded_boundaries_and_one_shared_resource_budget_are_enforced() {
        let bytes = workspace(
            vec![
                ("North", child("0.0", None)),
                ("South", child("0.00", None)),
            ],
            None,
        );
        let limits = Limits {
            max_cells: 3,
            ..Limits::default()
        };
        assert!(
            parse(&bytes, &limits)
                .unwrap_err()
                .to_string()
                .contains("cells")
        );
        let limits = Limits {
            max_metadata_items: 12,
            ..Limits::default()
        };
        assert!(
            parse(&bytes, &limits)
                .unwrap_err()
                .to_string()
                .contains("metadata")
        );
        let framed = record::frame(&bytes, false, &Limits::default(), Instant::now()).unwrap();
        let offset = framed
            .iter()
            .find(|record| record.id == 0x8e)
            .unwrap()
            .offset
            + 4;
        let header = framed
            .iter()
            .find(|record| record.id == 0x8f)
            .unwrap()
            .offset
            + 4;
        let mut wrong_offset = bytes.clone();
        wrong_offset[offset] ^= 1;
        assert!(parse(&wrong_offset, &Limits::default()).is_err());
        let mut wrong_length = bytes.clone();
        wrong_length[header] ^= 1;
        assert!(parse(&wrong_length, &Limits::default()).is_err());
    }

    #[test]
    fn external_workspaces_retain_records_without_inventing_sheets() {
        for id in [0x9, 0x209, 0x409] {
            let bytes = [
                rec(id, &[0, 0, 0, 1]),
                rec(0x42, &1252u16.to_le_bytes()),
                rec(0x17, &[8, b'B', b'o', b'o', b'k', b'.', b'x', b'l', b's']),
                rec(10, &[]),
            ]
            .concat();
            let workbook = parse(&bytes, &Limits::default()).unwrap();
            assert!(workbook.sheets.is_empty());
            assert_eq!(
                workbook.external_references[0].target.as_deref(),
                Some("Book.xls")
            );
            assert!(
                workbook
                    .diagnostics
                    .iter()
                    .any(|d| d.code == "legacy_workspace_record_source")
            );
        }
    }
}
