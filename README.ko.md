# Untack

[English](README.md)

Untack은 읽기 전용 Rust 라이브러리이자 CLI입니다. 에이전트가 참조할 수 있도록 스프레드시트에 저장된 내용을 추출하고, 원본 파일의 해시와 셀 출처를 함께 제공합니다.

[![스프레드시트에서 행을 찾고 셀 출처를 확인하는 20초 시연 영상](docs/media/untack-demo.jpg)](docs/media/untack-demo.mp4?raw=1)

[시연 영상 보기 (MP4, 20초)](docs/media/untack-demo.mp4?raw=1)

Untack은 파일 내용으로 형식을 판별합니다. 지원 형식은 OOXML 통합 문서(일부 Strict 및 정식 규격 이전 변형 포함), 한셀 Cell8 바이너리 `.cell`, Excel BIFF2–8 및 Nexcel 통합 문서, Excel 2002/2003 XML 스프레드시트입니다. Untack이 지원하는 방식으로 암호화된 파일은 암호를 직접 지정해 열 수 있습니다. 지원 형식이어도 파일에 저장된 기능에 따라 해석 범위가 달라집니다. 파일별로 해석한 범위를 확인하세요. [형식 및 기능별 지원 범위](docs/CAPABILITIES.md)

숫자 형식, 셀 병합, 표시 여부는 내용의 의미에 영향을 주므로 추출 결과에 포함합니다. `untack images`로 시트에 삽입된 그림의 목록을 보거나 그림을 파일로 저장할 수 있습니다. 저장된 차트 데이터를 추출하려면 `untack extract workbook.xlsx --charts`를 실행하세요. 글꼴, 색상, 채우기, 테두리, 표 스타일, 조건부 서식은 생략합니다.

## 설치

사용 중인 플랫폼에 맞는 압축 파일을 내려받으세요. 내려받은 파일의 SHA-256 해시를 릴리스 페이지의 `SHA256SUMS`와 대조하세요. 압축을 푼 뒤 실행 파일과 `settlement.cell`이 들어 있는 디렉터리에서 터미널을 여세요. [GitHub Releases](https://github.com/LimePencil/untack/releases)

`wasm32-wasip1`용 압축 파일을 사용하면 Node.js에서 통합 문서의 바이트를 넘겨 Markdown을 받을 수 있습니다. [Node.js에서 Untack 사용하기](docs/WASM.md)

## 목적에 맞는 출력 선택

| 할 일 | 명령 | 확인할 출력 |
| --- | --- | --- |
| 항목 이름과 주변 셀 확인 | `find`, `read --cells-only` | 저장된 값, 수식 텍스트, 시트 표시 여부, 셀 출처 |
| 검색 인덱스 만들기 | `chunks` | 문서 조각마다 JSON 레코드 하나. `text`는 임베딩하고 나머지 필드는 출처 정보로 저장합니다. |
| 통합 문서를 문서 형태로 읽기 | `export` | 저장된 값과 표를 담은 Markdown |
| 추출기가 보존한 정보 전체 확인 | `extract` | Untack의 통합 문서 모델을 담은 JSON. 통합 문서와 시트의 메타데이터, 셀 레코드, 해석 범위, 진단 정보를 포함합니다. |

특정 셀이 궁금하다면 먼저 `find`로 검색하세요. 답변에 필요한 최소 범위를 `read --cells-only`로 읽으세요. 출처 주소가 붙은 문서 조각이 필요하다면 `chunks`부터 실행한 뒤 출처에 명시된 셀만 읽으세요.

## 저장된 수식 확인

Linux나 macOS에서는 압축을 푼 디렉터리에서 다음 명령을 실행하세요.

```bash
./untack find settlement.cell --query "Travel allowance" --context 0
./untack read settlement.cell --sheet sheet:2 --range B3:C3 --cells-only
```

Windows PowerShell에서는 `untack.exe`로 같은 항목을 찾으세요.

```powershell
.\untack.exe find settlement.cell --query "Travel allowance" --context 0
.\untack.exe read settlement.cell --sheet sheet:2 --range B3:C3 --cells-only
```

검색 결과에서 `sheet:2`의 `Archive!A3`에 항목 이름이 있는 것을 확인할 수 있습니다. 범위 조회 결과에는 이 시트가 숨겨져 있다고 표시됩니다. B3에는 수식 `B4*2`와 계산 결과 12가 저장되어 있습니다. C3에는 계산 결과 16이 저장되어 있지만 수식 텍스트는 비어 있습니다. Untack은 별도 필드에 재구성한 수식 `C4*2`를 제공합니다. 두 셀에 저장된 계산 결과가 최신인지는 알 수 없습니다. 셀을 인용할 때는 각 셀의 `source`에 있는 통합 문서 해시, 시트 ID, 셀 주소를 사용하세요.

같은 통합 문서를 검색 인덱스에 넣으려면 Linux나 macOS에서 `./untack chunks settlement.cell --output settlement.jsonl`을 실행하세요. PowerShell에서는 `.\untack.exe`를 사용하세요. 문서 조각을 검색한 뒤에는 시트 ID와 셀 좌표를 `read --cells-only`에 넘겨 원본 셀을 확인하세요. 셀 병합, 정의된 이름 등 통합 문서의 메타데이터가 필요한 경우에는 `read`나 `inspect`를 사용하세요.

시트 이름과 범위를 확인하려면 `sheets`를, 해석 범위와 메타데이터를 확인하려면 `inspect`를, 전체 추출 결과를 JSON으로 받으려면 `extract`를 사용하세요. 통합 문서를 Markdown 파일로 저장하려면 `untack export report.cell --output report.md`를 실행하세요. `view`와 `read-table`은 조회 범위를 제한한 HTML 보기와 표 보기를 각각 제공합니다. `session`은 한 번 읽어 둔 통합 문서로 여러 번 질의할 때 사용합니다.

셀 출처를 포함한 질의 결과는 JSON으로 출력하고 `chunks`는 JSON Lines로 출력합니다. 종료 코드 `0`은 지원 범위 내 추출과 응답을 완료했다는 뜻입니다. `2`는 결과를 활용할 수 있지만 추출이 일부만 완료됐거나 응답이 잘렸다는 뜻입니다. `1`은 실패를 뜻합니다. `export`는 파일로 저장하도록 지정하지 않으면 Markdown을 표준 출력으로 내보냅니다.

숨겨진 내용도 기본으로 포함합니다. 수식 결과는 파일에 저장된 값을 사용하므로 최신 값인지 알 수 없습니다. 수식, 매크로, 외부 링크, DDE 서비스는 실행하지 않습니다. 원본과 같은 화면 렌더링과 통합 문서 편집은 지원 범위에 포함되지 않습니다.

- [문서 목차와 과거 검증 자료](docs/README.md)
- [명령, 옵션, 암호, 페이지 나누기, 세션을 다루는 CLI 가이드](docs/CLI.md)
- [변경 이력](CHANGELOG.md)
- [최신 지원 범위와 남은 한계](docs/CURRENT_STATUS.md)
- [공개 검사 재현과 비공개 데이터 사용 조건을 안내하는 개발 가이드](docs/DEVELOPMENT.md)

공개 검사를 실행하려면 `python3 scripts/check_project.py`를 사용하세요. 실제 통합 문서 모음과 일부 과거 검증 자료는 로컬에 보관합니다. 날짜별 보고서에는 당시 측정값과 사용한 실행 파일의 식별 정보가 남아 있습니다.

저장소에서 직접 설치하려면 프로젝트가 지정한 Rust 1.99.0 툴체인과 플랫폼에 맞는 C 링커가 필요합니다. `cargo install --path crates/untack-cli --locked`를 실행하세요. 예제를 실행할 때는 `PATH`에 있는 `untack`을 호출하고 `fixtures/synthetic/settlement.cell`을 입력으로 사용하세요.

Untack은 [MIT 라이선스](LICENSE)로 배포합니다. 유니코드 데이터는 [제3자 고지](third_party/UNICODE-NOTICE.txt)를 참고하세요.
