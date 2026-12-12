# Untack

[English](README.md)

Untack은 한셀의 네이티브 Cell8 형식, Excel 통합 문서, CSV와 TSV 파일에서 셀을 조회하는 읽기 전용 CLI이자 Rust 라이브러리입니다.

https://github.com/user-attachments/assets/fb42f772-878a-4208-a2d1-6cf4b943515f

[한셀 네이티브 Cell8 시연 영상 다운로드 (MP4, 22초)](docs/media/untack-demo.ko.mp4?raw=1)

조회 결과에는 저장된 값과 수식 정보가 나옵니다. 각 셀의 출처에는 원본 파일의 SHA-256 해시, 시트 ID, 셀 주소가 포함됩니다.

## 빠른 시작

[GitHub 릴리스](https://github.com/LimePencil/untack/releases)에서 사용 중인 플랫폼에 맞는 CLI 압축 파일을 내려받으세요. 파일의 SHA-256 해시를 릴리스 페이지의 `SHA256SUMS`와 대조하세요. 압축을 푼 뒤 실행 파일이 들어 있는 디렉터리에서 터미널을 여세요. 압축 파일에 네이티브 Cell8 예제가 들어 있지 않으면 [linked-report-native.cell](fixtures/hancell/linked-report-native.cell?raw=1)을 같은 디렉터리에 내려받으세요.

Linux x86-64용 `x86_64-unknown-linux-gnu` 빌드는 Ubuntu 22.04에서 검증합니다. 정적으로 링크한 `x86_64-unknown-linux-musl` 빌드는 glibc 없이 실행됩니다. Ubuntu 20.04나 AlmaLinux 8처럼 오래된 시스템에서는 릴리스에 musl 빌드가 있으면 그 빌드를 사용하세요.

예제 보고서는 다른 통합 문서를 참조합니다. 보고서 자체에 저장된 수식 계산 결과 6개를 읽습니다.

**Linux 또는 macOS**

```bash
./untack read linked-report-native.cell --sheet "Linked Report" --range B2:B7 --cells-only
```

**Windows PowerShell**

```powershell
.\untack.exe read linked-report-native.cell --sheet "Linked Report" --range B2:B7 --cells-only
```

이 명령은 JSON을 출력하고 종료 코드 `2`를 반환합니다. 통합 문서의 `extraction_status`는 `partial`이며, 이 파일에는 지원하지 않는 Cell8 확장 레코드가 있습니다. 응답에는 요청한 셀 6개가 모두 포함되어 있어 `response_status`는 `complete`입니다.

`B2`에 저장된 계산 결과는 `23`이며 최신인지는 알 수 없습니다. Untack은 보고서의 바이너리 수식 토큰에서 `'[source-native.cell]Source Data'!$B$2`를 재구성해 셀 항목의 `data.formula.derived_expression.value`에 표시합니다. 예제에는 보고서만 들어 있으므로 참조 대상인 통합 문서는 없습니다.

`B2`를 인용할 때는 `source.file_hash`의 원본 보고서 SHA-256 해시, `source.sheet_id`의 시트 ID `sheet2`, `source.range`의 셀 주소 `B2`를 사용하세요.

## 목적에 맞는 명령 선택

| 할 일 | 명령 | 출력 |
| --- | --- | --- |
| 항목 이름과 주변 셀 확인 | `find`, `read --cells-only` | 저장된 값, 수식 텍스트, 시트 표시 여부, 셀 출처 |
| 검색 인덱스 만들기 | `chunks` | 검색용 텍스트와 출처를 담은 JSON 레코드. 텍스트는 임베딩하고 출처는 메타데이터로 보관합니다. |
| 저장된 값과 표를 문서로 읽기 | `export` | 저장된 값과 표를 담은 Markdown |
| 추출 결과 전체 확인 | `extract` | 셀, 메타데이터, 해석 범위, 진단 정보를 포함한 통합 문서 모델의 JSON |

저장된 차트 데이터와 출처를 조회하려면 `untack charts workbook.xlsx`를 실행하세요.

OOXML 예제 통합 문서 `settlement.cell`에서 검색용 레코드를 추출하려면 Linux나 macOS에서 `./untack chunks settlement.cell --output settlement.jsonl`을 실행하세요. PowerShell에서는 `.\untack.exe`를 사용하세요. Untack은 `settlement.jsonl`에 레코드를 JSON Lines 형식으로 저장하고, 저장 결과를 담은 JSON을 표준 출력으로 내보냅니다. 인덱스에서 찾은 레코드의 시트 ID와 셀 범위를 `read --cells-only`에 넘기면 원본 셀을 확인할 수 있습니다.

표의 일부만 전달할 때는 `chunks --with-context`를 사용하세요. 각 레코드의 `context_text`에는 파일 형식과 시트 이름, 셀 주소, 문서에서 찾은 제목·열 이름·단위 후보가 들어갑니다. 검색에는 이 필드를 쓰고 검증을 위해 원본 레코드를 보관하세요. [문맥 표시와 한계](docs/CLI.md#document-context)와 [검색 평가](docs/RETRIEVAL.md)도 확인하세요.

UTF-8 텍스트 파일은 [CSV 또는 TSV 형식](docs/CLI.md#csv-and-tsv)을 직접 지정하세요. 예를 들어 `./untack chunks expenses.csv --input-format csv --with-context`는 앞자리의 0을 보존하고 수식도 문자열로 읽습니다. Node.js에서는 파일을 한 번 열어 [검색용 텍스트를 추출하고 원본 셀을 검증](docs/WASM.md#index-passages-from-one-snapshot)할 수 있습니다.

## 문서

- [지원 형식과 해석 범위](docs/CAPABILITIES.md)
- [CLI 명령, 출력 형식, 종료 코드, 세션](docs/CLI.md)
- [WASI 압축 파일로 Node.js에서 Untack 사용하기](docs/WASM.md)
- [문서 목차와 연구 보고서](docs/README.md)
- [현재 지원 현황](docs/CURRENT_STATUS.md)
- [개발 가이드와 공개 검사](docs/DEVELOPMENT.md)
- [기여 가이드](CONTRIBUTING.md)
- [변경 이력](CHANGELOG.md)

저장소에서 직접 설치하려면 프로젝트가 지정한 Rust 1.99.0 툴체인과 플랫폼에 맞는 C 링커를 준비하세요. `cargo install --path crates/untack-cli --locked`를 실행하세요. 빠른 시작 예제에서는 `PATH`에 있는 `untack`을 호출하고 `fixtures/hancell/linked-report-native.cell`을 입력으로 사용하세요.

Untack은 [MIT 라이선스](LICENSE)로 배포합니다. 유니코드 데이터는 [제3자 고지](third_party/UNICODE-NOTICE.txt)를 참고하세요.
