//! Native chart evidence from Cell8 worksheet records.

use super::{
    Budget, Record, diagnostic, images, modern_substream_end,
    record::{malformed, read_f64, read_u16, read_u32},
};
use crate::{
    model::{Chart, ChartPoint, ChartSeries, Severity, Sheet},
    package::PackageError,
};

const CHART_RECORD: u16 = 0x7ef0;

pub(super) fn extract_native_sheet(
    records: &[Record<'_>],
    stream_name: &str,
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    let mut index = 0;
    while let Some(record) = records.get(index) {
        budget.time()?;
        index = match record.id {
            0x0809 => {
                modern_substream_end(records, index)
                    .ok_or_else(|| malformed("nested substream has no EOF"))?
                    + 1
            }
            _ => index + 1,
        };
        if record.id != CHART_RECORD {
            continue;
        }
        match decode_chart(*record, stream_name, budget) {
            Ok((chart, title_issue)) => {
                sheet.charts.push(chart);
                if let Some(message) = title_issue {
                    sheet.diagnostics.push(diagnostic(
                        "cell8_chart_content_unsupported",
                        Severity::Warning,
                        stream_name,
                        format!("Chart title at byte {}: {message}", record.offset),
                        budget,
                    )?);
                }
            }
            Err(PackageError::MalformedPackage(message)) => sheet.diagnostics.push(diagnostic(
                "cell8_chart_content_unsupported",
                Severity::Warning,
                stream_name,
                format!("Chart record at byte {}: {message}", record.offset),
                budget,
            )?),
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

struct ChartReader<'a> {
    rest: &'a [u8],
}

impl<'a> ChartReader<'a> {
    fn take(&mut self, size: usize) -> Result<&'a [u8], PackageError> {
        let (value, rest) = self
            .rest
            .split_at_checked(size)
            .ok_or_else(|| malformed("truncated Cell8 chart"))?;
        self.rest = rest;
        Ok(value)
    }

    fn expect(&mut self, bytes: &[u8]) -> Result<(), PackageError> {
        if self.take(bytes.len())? != bytes {
            return Err(malformed("unrecognized Cell8 chart layout"));
        }
        Ok(())
    }

    fn word(&mut self) -> Result<u16, PackageError> {
        read_u16(self.take(2)?, 0)
    }

    fn dword(&mut self) -> Result<u32, PackageError> {
        read_u32(self.take(4)?, 0)
    }

    fn class(&mut self, name: &[u8], version: u16) -> Result<(), PackageError> {
        if self.word()? as usize != name.len() {
            return Err(malformed("unexpected Cell8 chart class name size"));
        }
        self.expect(name)?;
        if self.word()? != version {
            return Err(malformed("unrecognized Cell8 chart class version"));
        }
        Ok(())
    }

    fn string(&mut self, budget: &mut Budget<'_>) -> Result<String, PackageError> {
        let size = self.dword()? as usize;
        let bytes = self.take(size)?;
        // The Unicode copy follows the ANSI copy and its two-byte terminator.
        let ansi_end = bytes
            .iter()
            .position(|byte| *byte == 0)
            .ok_or_else(|| malformed("missing ANSI terminator in Cell8 chart string"))?;
        if bytes.get(ansi_end + 1) != Some(&0) {
            return Err(malformed("invalid ANSI terminator in Cell8 chart string"));
        }
        let wide = bytes[ansi_end + 2..]
            .strip_suffix(&[0, 0])
            .filter(|wide| wide.len() % 2 == 0)
            .ok_or_else(|| malformed("invalid Unicode copy of Cell8 chart string"))?;
        budget.string_bound(wide.len() / 2)?;
        let value = char::decode_utf16(
            wide.as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]])),
        )
        .collect::<Result<String, _>>()
        .map_err(|_| malformed("invalid UTF-16 in Cell8 chart string"))?;
        budget.text(&value)?;
        Ok(value)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CacheClass {
    String,
    Double,
    Value,
}

struct GridReader<'a> {
    reader: ChartReader<'a>,
    classes: Vec<CacheClass>,
}

impl GridReader<'_> {
    fn class(&mut self) -> Result<CacheClass, PackageError> {
        // Class indices in this object graph start after the chart, grid,
        // matrix, and collection descriptors. New classes are declared inline.
        let id = self.reader.dword()?;
        let index =
            id.checked_sub(5)
                .ok_or_else(|| malformed("invalid chart cache class index"))? as usize;
        if let Some(class) = self.classes.get(index) {
            return Ok(*class);
        }
        if index != self.classes.len() {
            return Err(malformed("out-of-order chart cache class declaration"));
        }
        let class = match self.reader.rest.get(2..) {
            Some(rest) if rest.starts_with(b"VtString\0") => {
                self.reader.class(b"VtString\0", 2)?;
                CacheClass::String
            }
            Some(rest) if rest.starts_with(b"VtDouble\0") => {
                self.reader.class(b"VtDouble\0", 1)?;
                CacheClass::Double
            }
            Some(rest) if rest.starts_with(b"VtValue\0") => {
                self.reader.class(b"VtValue\0", 1)?;
                CacheClass::Value
            }
            _ => return Err(malformed("unsupported Cell8 chart cache class")),
        };
        if self.classes.contains(&class) {
            return Err(malformed("duplicate Cell8 chart cache class declaration"));
        }
        self.classes.push(class);
        Ok(class)
    }

    fn point(
        &mut self,
        ordinal: &mut u32,
        budget: &mut Budget<'_>,
    ) -> Result<Option<String>, PackageError> {
        budget.time()?;
        if self.reader.dword()? != *ordinal {
            return Err(malformed("out-of-order Cell8 chart cache slot"));
        }
        *ordinal += 1;
        let value = match self.class()? {
            CacheClass::String => {
                let value = self.reader.string(budget)?;
                self.reader.take(1)?;
                Some(value)
            }
            CacheClass::Double => {
                let value = read_f64(self.reader.take(8)?, 0)?;
                let status = self.reader.word()?;
                if value.is_finite() && status == 0xffff {
                    let value = value.to_string();
                    budget.text(&value)?;
                    Some(value)
                } else {
                    None
                }
            }
            CacheClass::Value => return Err(malformed("invalid Cell8 chart cache value")),
        };
        if self.class()? != CacheClass::Value || self.reader.dword()? != 4 {
            return Err(malformed("invalid Cell8 chart cache value trailer"));
        }
        Ok(value)
    }
}

fn decode_chart(
    record: Record<'_>,
    stream_name: &str,
    budget: &mut Budget<'_>,
) -> Result<(Chart, Option<String>), PackageError> {
    let payload = record.data;
    if read_u32(payload, 0)? != 1 || read_u16(payload, 4)? != 0x67 {
        return Err(malformed("unsupported Cell8 chart record envelope"));
    }
    // The two observed object envelopes differ by two saved range references.
    let start = match read_u16(payload, 43)? {
        0x000f => 72,
        0x001f => 88,
        _ => return Err(malformed("unsupported Cell8 chart object envelope")),
    };
    let mut reader = ChartReader {
        rest: payload
            .get(start..)
            .ok_or_else(|| malformed("truncated Cell8 chart envelope"))?,
    };
    reader.class(b"VtChart\0", 6)?;
    reader.expect(&[1, 0, 0, 0, 1, 0, 0, 0])?;
    reader.class(b"VtDataGrid\0", 1)?;
    reader.expect(&[2, 0, 0, 0])?;
    reader.class(b"VtMatrix\0", 1)?;
    reader.expect(&[3, 0, 0, 0])?;
    reader.class(b"VtCollection\0", 1)?;
    let saved_count = u32::from(reader.word()?);
    reader.expect(&[4, 0, 0, 0])?;
    reader.class(b"VtObject\0", 1)?;
    // Matrix includes a header row with categories and a header column with
    // series names. The empty top-left slot is represented by the sentinel.
    let series_count = u32::from(reader.word()?)
        .checked_sub(1)
        .ok_or_else(|| malformed("invalid Cell8 chart series dimension"))?;
    let category_count = u32::from(reader.word()?)
        .checked_sub(1)
        .ok_or_else(|| malformed("invalid Cell8 chart category dimension"))?;
    reader.expect(&[0xff; 4])?;
    let slot_count = (u64::from(series_count) + 1) * (u64::from(category_count) + 1) - 1;
    if (saved_count != 0 && u64::from(saved_count) != slot_count)
        || slot_count > (reader.rest.len() / 16) as u64
    {
        return Err(malformed("inconsistent Cell8 chart cache dimensions"));
    }
    budget.metadata_item()?;
    budget.text(stream_name)?;
    let mut grid = GridReader {
        reader,
        classes: Vec::new(),
    };
    let mut ordinal = 2;
    let mut categories = Vec::new();
    for index in 0..category_count {
        if let Some(value) = grid.point(&mut ordinal, budget)? {
            budget.metadata_item()?;
            categories.push(ChartPoint { index, value });
        }
    }
    let mut series = Vec::new();
    for _ in 0..series_count {
        budget.metadata_item()?;
        let name = grid
            .point(&mut ordinal, budget)?
            .filter(|name| !name.is_empty());
        let mut values = Vec::new();
        for index in 0..category_count {
            if let Some(value) = grid.point(&mut ordinal, budget)? {
                budget.metadata_item()?;
                values.push(ChartPoint { index, value });
            }
        }
        if !series.is_empty() {
            for point in &categories {
                budget.metadata_item()?;
                budget.text(&point.value)?;
            }
        }
        series.push(ChartSeries {
            kind: String::new(),
            name,
            categories: categories.clone(),
            values,
            bubble_sizes: Vec::new(),
        });
    }
    grid.reader.expect(&[1, 0, 1, 0])?;
    if u32::from(grid.reader.word()?) != category_count
        || u32::from(grid.reader.word()?) != series_count
    {
        return Err(malformed("inconsistent Cell8 chart cache trailer"));
    }
    let properties = grid.reader.rest;
    let kind = chart_kind(properties);
    for item in &mut series {
        budget.text(kind)?;
        item.kind = kind.to_owned();
    }
    let (title, title_issue) = match chart_title(properties, &grid.classes, budget) {
        Ok(title) => (title, None),
        Err(PackageError::MalformedPackage(message)) => (None, Some(message)),
        Err(error) => return Err(error),
    };
    Ok((
        Chart {
            title,
            source_part: stream_name.to_owned(),
            source_offset: Some(record.offset as u64),
            anchor: images::anchor(&payload[8..30], true),
            series,
        },
        title_issue,
    ))
}

fn chart_kind(properties: &[u8]) -> &'static str {
    const SOURCE_CLASS: &[u8] = b"\x0d\0VtDataSource\0\x01\0";
    let Some(at) = properties
        .windows(SOURCE_CLASS.len())
        .position(|marker| marker == SOURCE_CLASS)
    else {
        return "unknown";
    };
    let Some(fields) = properties.get(at + SOURCE_CLASS.len()..) else {
        return "unknown";
    };
    // VtDataSource version 1 precedes the worksheet-range descriptors.
    if !fields.starts_with(&[4, 0, 0, 0, 4, 0, 0, 0])
        || fields.get(28..41) != Some(b"\x09\0VtWindow\0\x03\0")
    {
        return "unknown";
    }
    match read_u16(fields, 18) {
        Ok(1) => "column",
        Ok(3) => line_or_scatter(&properties[..at]),
        Ok(11) => "bar",
        Ok(14) => "pie",
        Ok(15) => "doughnut",
        Ok(18) => "radar",
        _ => "unknown",
    }
}

fn line_or_scatter(properties: &[u8]) -> &'static str {
    const AXIS_CLASS: &[u8] = b"\x07\0VtAxis\0\x06\0";
    let Some(axis) = properties
        .windows(AXIS_CLASS.len())
        .position(|marker| marker == AXIS_CLASS)
    else {
        return "unknown";
    };
    let fields = &properties[axis + AXIS_CLASS.len()..];
    // Line and scatter share a VtDataSource type. The first axis uses
    // the numeric form for scatter instead of the categorical form.
    if !fields.starts_with(&[0, 0, 1, 0])
        || fields.get(12..24) != Some(b"\x08\0VtBytes\0\x01\0")
        || fields.get(24..38) != Some(&[0, 0, 0, 0, 6, 0, 0, 0, 4, 0, 0, 0, 10, 0])
    {
        return "unknown";
    }
    match read_u16(fields, 38) {
        Ok(0) => "line",
        Ok(1) => "scatter",
        _ => "unknown",
    }
}

fn chart_title(
    properties: &[u8],
    classes: &[CacheClass],
    budget: &mut Budget<'_>,
) -> Result<Option<String>, PackageError> {
    const TITLE_CLASS: &[u8] = b"\x0d\0VtChartTitle\0\x01\0";
    let mut matches = properties
        .windows(TITLE_CLASS.len())
        .enumerate()
        .filter(|(_, marker)| *marker == TITLE_CLASS);
    let Some((at, _)) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() {
        return Err(malformed("ambiguous Cell8 chart title"));
    }
    budget.time()?;
    let mut reader = ChartReader {
        rest: &properties[at + TITLE_CLASS.len()..],
    };
    reader.expect(&[12, 0, 0, 0])?;
    reader.take(4)?; // Text object instance.
    reader.expect(&[13, 0, 0, 0])?;
    reader.take(16)?; // Text layout properties.
    let block = reader.dword()?;
    reader.expect(&[14, 0, 0, 0])?;
    let first_child = reader.dword()?;
    let mut title_instance = block
        .checked_add(1)
        .ok_or_else(|| malformed("invalid Cell8 title instance"))?;
    let is_string = |id: u32| {
        id.checked_sub(5).and_then(|id| classes.get(id as usize)) == Some(&CacheClass::String)
    };
    if first_child == title_instance {
        // Font face string and font properties precede the actual title.
        if !is_string(reader.dword()?) {
            return Err(malformed("unsupported Cell8 chart title font"));
        }
        let font_size = reader.dword()? as usize;
        reader.take(font_size)?;
        reader.take(1)?;
        reader.take(50)?;
        title_instance = title_instance
            .checked_add(1)
            .ok_or_else(|| malformed("invalid Cell8 title instance"))?;
    } else if first_child == 17 {
        // A default font has numeric properties and no face string.
        reader.take(42)?;
    } else {
        return Err(malformed("unsupported Cell8 chart title font"));
    }
    if reader.dword()? != title_instance || !is_string(reader.dword()?) {
        return Err(malformed("unsupported Cell8 chart title encoding"));
    }
    Ok(Some(reader.string(budget)?).filter(|text| !text.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::Limits;
    use std::time::Instant;

    fn class(bytes: &mut Vec<u8>, name: &[u8], version: u16) {
        bytes.extend((name.len() as u16).to_le_bytes());
        bytes.extend(name);
        bytes.extend(version.to_le_bytes());
    }

    fn text(bytes: &mut Vec<u8>, value: &str) {
        let mut payload = vec![b'?', 0, 0];
        payload.extend(value.encode_utf16().flat_map(u16::to_le_bytes));
        payload.extend([0, 0]);
        bytes.extend((payload.len() as u32).to_le_bytes());
        bytes.extend(payload);
    }

    fn chart_payload() -> Vec<u8> {
        let mut bytes = vec![0; 72];
        bytes[0] = 1;
        bytes[4] = 0x67;
        bytes[8..10].copy_from_slice(&0x0606u16.to_le_bytes());
        bytes[10..12].copy_from_slice(&3u16.to_le_bytes());
        bytes[14..18].copy_from_slice(&1u32.to_le_bytes());
        bytes[20..22].copy_from_slice(&8u16.to_le_bytes());
        bytes[24..28].copy_from_slice(&13u32.to_le_bytes());
        bytes[41] = 0x11;
        bytes[43] = 0x0f;
        class(&mut bytes, b"VtChart\0", 6);
        bytes.extend([1, 0, 0, 0, 1, 0, 0, 0]);
        class(&mut bytes, b"VtDataGrid\0", 1);
        bytes.extend(2u32.to_le_bytes());
        class(&mut bytes, b"VtMatrix\0", 1);
        bytes.extend(3u32.to_le_bytes());
        class(&mut bytes, b"VtCollection\0", 1);
        bytes.extend(7u16.to_le_bytes());
        bytes.extend(4u32.to_le_bytes());
        class(&mut bytes, b"VtObject\0", 1);
        bytes.extend([2, 0, 4, 0, 0xff, 0xff, 0xff, 0xff]);

        for (ordinal, name) in (2u32..).zip(["1월", "2월", "3월", "항목"]) {
            bytes.extend(ordinal.to_le_bytes());
            bytes.extend(5u32.to_le_bytes());
            if ordinal == 2 {
                class(&mut bytes, b"VtString\0", 2);
            }
            text(&mut bytes, name);
            bytes.push(0);
            bytes.extend(6u32.to_le_bytes());
            if ordinal == 2 {
                class(&mut bytes, b"VtValue\0", 1);
            }
            bytes.extend(4u32.to_le_bytes());
        }
        for (ordinal, value) in (6u32..).zip([4.5f64, f64::NAN, 8.5]) {
            bytes.extend(ordinal.to_le_bytes());
            bytes.extend(7u32.to_le_bytes());
            if ordinal == 6 {
                class(&mut bytes, b"VtDouble\0", 1);
            }
            bytes.extend(value.to_le_bytes());
            bytes.extend(0xffffu16.to_le_bytes());
            bytes.extend(6u32.to_le_bytes());
            bytes.extend(4u32.to_le_bytes());
        }
        bytes.extend([1, 0, 1, 0, 3, 0, 1, 0]);
        class(&mut bytes, b"VtChartTitle\0", 1);
        bytes.extend(12u32.to_le_bytes());
        bytes.extend(149u32.to_le_bytes());
        bytes.extend(13u32.to_le_bytes());
        bytes.extend([0; 16]);
        bytes.extend(150u32.to_le_bytes());
        bytes.extend(14u32.to_le_bytes());
        bytes.extend(151u32.to_le_bytes());
        bytes.extend(5u32.to_le_bytes());
        text(&mut bytes, "font face");
        bytes.extend([0; 51]);
        bytes.extend(152u32.to_le_bytes());
        bytes.extend(5u32.to_le_bytes());
        text(&mut bytes, "분기별 수량");
        class(&mut bytes, b"VtDataSource\0", 1);
        bytes.extend([4, 0, 0, 0, 4, 0, 0, 0]);
        bytes.extend([0; 10]);
        bytes.extend(1u16.to_le_bytes());
        bytes.extend([0; 8]);
        class(&mut bytes, b"VtWindow\0", 3);
        bytes
    }

    fn record(offset: usize, id: u16, data: &[u8]) -> Record<'_> {
        Record {
            id,
            offset,
            header_size: 4,
            data,
        }
    }

    fn budget(limits: &Limits) -> Budget<'_> {
        Budget {
            limits,
            started: Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        }
    }

    #[test]
    fn native_chart_preserves_saved_unicode_labels_and_sparse_values() {
        let bytes = chart_payload();
        let mut sheet = Sheet::new("s", "Sheet", 0, "Workbook");
        let limits = Limits::default();
        extract_native_sheet(
            &[record(0x1430, CHART_RECORD, &bytes)],
            "Workbook",
            &mut sheet,
            &mut budget(&limits),
        )
        .unwrap();

        assert!(sheet.cells.is_empty());
        assert!(sheet.diagnostics.is_empty());
        assert_eq!(sheet.charts.len(), 1);
        let chart = &sheet.charts[0];
        assert_eq!(chart.source_part, "Workbook");
        assert_eq!(chart.source_offset, Some(0x1430));
        assert_eq!(chart.anchor.unwrap().to_string(), "D2:I14");
        assert_eq!(chart.title.as_deref(), Some("분기별 수량"));
        assert_eq!(chart.series.len(), 1);
        let series = &chart.series[0];
        assert_eq!(series.kind, "column");
        assert_eq!(series.name.as_deref(), Some("항목"));
        assert_eq!(series.categories[1].value, "2월");
        assert_eq!(series.values.len(), 2);
        assert_eq!(series.values[0].index, 0);
        assert_eq!(series.values[0].value, "4.5");
        assert_eq!(series.values[1].index, 2);
        assert_eq!(series.values[1].value, "8.5");
    }

    #[test]
    fn native_chart_skips_nested_records_and_diagnoses_truncated_cache() {
        let mut sheet = Sheet::new("s", "Sheet", 0, "Workbook");
        let bytes = chart_payload();
        let mut alternate = bytes.clone();
        alternate[43] = 0x1f;
        alternate.splice(72..72, [0; 16]);
        let records = [
            record(30, 0x0809, &[]),
            record(34, CHART_RECORD, &bytes),
            record(700, 0x000a, &[]),
            record(704, CHART_RECORD, &bytes[..180]),
            record(888, CHART_RECORD, &alternate),
        ];
        extract_native_sheet(
            &records,
            "Workbook",
            &mut sheet,
            &mut budget(&Limits::default()),
        )
        .unwrap();
        assert_eq!(sheet.charts.len(), 1);
        assert_eq!(sheet.charts[0].source_offset, Some(888));
        assert_eq!(sheet.diagnostics.len(), 1);
        assert_eq!(sheet.diagnostics[0].code, "cell8_chart_content_unsupported");
    }

    #[test]
    fn native_chart_obeys_metadata_limit() {
        let mut sheet = Sheet::new("s", "Sheet", 0, "Workbook");
        let bytes = chart_payload();
        let limits = Limits {
            max_metadata_items: 3,
            ..Limits::default()
        };
        let error = extract_native_sheet(
            &[record(30, CHART_RECORD, &bytes)],
            "Workbook",
            &mut sheet,
            &mut budget(&limits),
        )
        .unwrap_err();
        assert!(matches!(error, PackageError::Limit(_)));
        assert!(sheet.charts.is_empty());
        assert!(sheet.diagnostics.is_empty());
    }
}
