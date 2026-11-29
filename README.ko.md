# Untack

[English](README.md)

Untack은 Excel과 한셀 파일에 저장된 셀 값과 수식을 조회하는 읽기 전용 CLI이자 Rust 라이브러리입니다. 셀 조회 결과에는 원본 파일의 SHA-256 해시, 시트 ID, 셀 주소가 함께 나옵니다.

## 빠른 시작

[GitHub 릴리스](https://github.com/LimePencil/untack/releases)에서 사용 중인 플랫폼에 맞는 CLI 압축 파일을 내려받으세요. 파일의 SHA-256 해시를 릴리스 페이지의 `SHA256SUMS`와 대조하세요. 압축을 푼 뒤 실행 파일과 예제 통합 문서 `settlement.cell`이 들어 있는 디렉터리에서 터미널을 여세요.

### 항목 이름 찾기

**Linux 또는 macOS**

```bash
./untack find settlement.cell --query "Travel allowance" --context 0
```

**Windows PowerShell**

```powershell
.\untack.exe find settlement.cell --query "Travel allowance" --context 0
```

검색 결과는 `Archive!A3`을 가리킵니다. 결과의 `source.sheet_id`는 `sheet:2`이고, `source.range`는 `A3`입니다.

### 항목 오른쪽 셀 읽기

검색 결과의 시트 ID를 `--sheet-id`에 넘기세요. `A3` 오른쪽에 있는 두 셀의 범위는 `B3:C3`입니다.

**Linux 또는 macOS**

```bash
./untack read settlement.cell --sheet-id sheet:2 --range B3:C3 --cells-only
```

**Windows PowerShell**

```powershell
.\untack.exe read settlement.cell --sheet-id sheet:2 --range B3:C3 --cells-only
```

조회 결과의 `read_scope.sheet_visibility` 값은 `hidden`입니다. `B3`에는 수식 텍스트 `B4*2`와 계산 결과 12가 저장되어 있습니다. `C3`에는 계산 결과 16이 저장되어 있고 수식 텍스트는 비어 있습니다. Untack이 재구성한 `C4*2`는 별도 필드에 나옵니다. 저장된 계산 결과가 최신인지는 알 수 없습니다. 셀을 인용할 때는 각 셀의 `source`에 있는 통합 문서 해시, 시트 ID, 셀 주소를 사용하세요.

[![스프레드시트에서 행을 찾고 셀 출처를 확인하는 20초 시연 영상](docs/media/untack-demo.jpg)](docs/media/untack-demo.mp4?raw=1)

[시연 영상 보기 (MP4, 20초)](docs/media/untack-demo.mp4?raw=1)

## 목적에 맞는 명령 선택

| 할 일 | 명령 | 출력 |
| --- | --- | --- |
| 항목 이름과 주변 셀 확인 | `find`, `read --cells-only` | 저장된 값, 수식 텍스트, 시트 표시 여부, 셀 출처 |
| 검색 인덱스 만들기 | `chunks` | 검색용 텍스트와 출처를 담은 JSON 레코드. 텍스트는 임베딩하고 출처는 메타데이터로 보관합니다. |
| 저장된 값과 표를 문서로 읽기 | `export` | 저장된 값과 표를 담은 Markdown |
| 추출 결과 전체 확인 | `extract` | 셀, 메타데이터, 해석 범위, 진단 정보를 포함한 통합 문서 모델의 JSON |

저장된 차트 데이터를 추출하려면 `untack extract workbook.xlsx --charts`를 실행하세요.

예제 통합 문서에서 검색용 레코드를 추출하려면 Linux나 macOS에서 `./untack chunks settlement.cell --output settlement.jsonl`을 실행하세요. PowerShell에서는 `.\untack.exe`를 사용하세요. Untack은 `settlement.jsonl`에 레코드를 JSON Lines 형식으로 저장하고, 저장 결과를 담은 JSON을 표준 출력으로 내보냅니다. 인덱스에서 찾은 레코드의 시트 ID와 셀 범위를 `read --cells-only`에 넘기면 원본 셀을 확인할 수 있습니다.

## 문서

- [지원 형식과 해석 범위](docs/CAPABILITIES.md)
- [CLI 명령, 출력 형식, 종료 코드, 세션](docs/CLI.md)
- [WASI 압축 파일로 Node.js에서 Untack 사용하기](docs/WASM.md)
- [문서 목차와 연구 보고서](docs/README.md)
- [현재 지원 현황](docs/CURRENT_STATUS.md)
- [개발 가이드와 공개 검사](docs/DEVELOPMENT.md)
- [기여 가이드](CONTRIBUTING.md)
- [변경 이력](CHANGELOG.md)

저장소에서 직접 설치하려면 프로젝트가 지정한 Rust 1.99.0 툴체인과 플랫폼에 맞는 C 링커를 준비하세요. `cargo install --path crates/untack-cli --locked`를 실행하세요. 빠른 시작 예제에서는 `PATH`에 있는 `untack`을 호출하고 `fixtures/synthetic/settlement.cell`을 입력으로 사용하세요.

Untack은 [MIT 라이선스](LICENSE)로 배포합니다. 유니코드 데이터는 [제3자 고지](third_party/UNICODE-NOTICE.txt)를 참고하세요.
