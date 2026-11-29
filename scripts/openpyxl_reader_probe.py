#!/usr/bin/env python3
"""Read all saved cell values, without trusting producer-declared dimensions."""
import datetime
import hashlib
import json
from pathlib import Path
import sys
import time

import openpyxl
from openpyxl.utils.datetime import to_excel


def main():
    include_values = '--values' in sys.argv
    started = time.perf_counter()
    sheets = []
    # A binary handle bypasses the filename-extension gate for OOXML .cell files.
    with open(sys.argv[1], 'rb') as source:
        workbook = openpyxl.load_workbook(source, read_only=True, data_only=True, keep_links=False)
        for sheet in workbook.worksheets:
            sheet.reset_dimensions()
            cells = []
            visited = 0
            for row in sheet.iter_rows():
                for cell in row:
                    visited += 1
                    value = cell.value
                    if value is None or isinstance(value, str) and not value.strip():
                        continue
                    if cell.data_type == 'e':
                        kind = 'error'
                    elif isinstance(value, bool):
                        kind = 'bool'
                    elif isinstance(value, (int, float)):
                        kind = 'number'
                        value = float(value)
                    elif isinstance(value, (datetime.datetime, datetime.date, datetime.time, datetime.timedelta)):
                        # Compare dates as underlying serials; library rounding can differ.
                        kind = 'number'
                        value = to_excel(value, workbook.epoch)
                    else:
                        kind = 'text'
                    cells.append([cell.row, cell.column, kind, value])
            cells.sort(key=lambda cell: (cell[0], cell[1]))
            digest = hashlib.sha256()
            for row, col, _, _ in cells:
                digest.update(f'{row},{col}\n'.encode())
            result = dict(name=sheet.title, visited_records=visited, populated=len(cells), coordinate_sha256=digest.hexdigest())
            if include_values:
                result['values'] = cells
            sheets.append(result)
        workbook.close()
    elapsed = time.perf_counter() - started
    rss = next(int(line.split()[1]) for line in Path('/proc/self/status').read_text().splitlines() if line.startswith('VmHWM:'))
    print(json.dumps(dict(reader='openpyxl', version=openpyxl.__version__, parse_seconds=elapsed, peak_rss_kib=rss, sheets=sheets), ensure_ascii=False))


if __name__ == '__main__':
    main()
