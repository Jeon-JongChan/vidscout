---
type: specification
version: 1
---
# vidscout 명령과 JSON 계약 초안

아래 예시는 설계용이다. 명령은 포터블 `bin`을 현재 세션 PATH에 추가한 뒤 실행한다. `$url`은 선택한 YouTube 영상 한 건이다.

```powershell
vidscout search "parry hit feedback" --limit 5
vidscout transcript $url --out .tools/runs
vidscout visual $url --fast-storyboard --out .tools/runs
vidscout visual $url --stream-capture --width 320 --max-frames 16 --out .tools/runs
vidscout visual $url --stream-capture --start 42 --end 46 --zoom --width 640 --max-frames 4 --out .tools/runs
vidscout analyze-prep $url --mode game --out .tools/runs
```

## 실행 경로

```mermaid
flowchart TD
    S[키워드 검색] --> U[후보 영상 선택]
    U --> P[analyze-prep]
    P --> T[수동 자막 → 자동 자막]
    T -->|정제 후 본문 있음| X[텍스트]
    T -->|둘 다 없거나 비어 있음| W[오디오 전용 → 로컬 STT]
    W --> X
    T -->|접근 오류| E[오류 기록]
    P --> V{시각 경로}
    V -->|game| C[구간 스트리밍 시트]
    V -->|code 또는 auto| B[스토리보드]
    B -->|auto에서 보드 없음| C
    B --> J[결과 JSON]
    C --> J
    X --> J
    E --> J
    J --> A[실제 본문 또는 이미지 열기]
    A -->|시각 분석에 전체 시트 없음| C
    A -->|전체 시트 확인 후 세부 판독 필요| Z[visual 구간 한정 zoom]
    Z --> A
```

- `search`는 공백뿐인 검색어를 거절한다. `--limit`은 양의 정수이고 기본 5다. 길이 제한을 두지 않는다.
- 나머지는 단일 YouTube URL을 받는다. 재생목록 전체와 실시간 방송은 처리하지 않는다. `visual`은 두 모드 중 하나만 받는다. `--start`, `--end`, `--max-frames`, `--width`, `--zoom`은 스트리밍 전용이다. [프로필 선택과 시간 계산](capture.md)을 따른다.
- `analyze-prep`의 기본 모드는 `auto`다. 모두 텍스트와 시각을 시도한다. `code`는 자막과 저비용 보드, `game`은 전체 스캔과 텍스트를 준비한다. `auto`는 보드가 제공되지 않을 때만 전체 스캔을 대신 만든다. 네트워크 오류가 발생하면 비용이 큰 작업으로 자동 전환하지 않는다. 어느 모드도 자동 확대하지 않는다.
- 시각 분석을 요청받은 에이전트는 [스킬 초안](SKILL.md)에 따라 전체 스캔을 먼저 실행한다. 통합이 먼저 필요하면 `game`으로 시작할 수 있다. 같은 영상의 유효한 전체 시트는 재사용한다. 보드만으로 이 조건을 충족할 수 없다.
- `--out`은 작업 상위 폴더다. 호출마다 고유 하위 폴더를 새로 만들고 기존 결과를 보존한다. JSON 경로는 절대 경로다. 표준 출력은 UTF-8 JSON 한 건으로 제한하고 진행 메시지는 표준 오류로 보낸다.

## 필드와 종료 상태

모든 응답에 `schema_version`, `command`, `status`, `elapsed_ms`, `errors`를 둔다. 검색 예시는 가상 데이터다.

```json
{"schema_version":1,"command":"search","status":"ok","elapsed_ms":143,"results":[{"title":"패링 예시","view_count":null,"duration_sec":60,"url":"https://www.youtube.com/watch?v=example0001"}],"errors":[]}
```

파일을 만드는 명령은 `results` 대신 아래 구조를 사용한다. 예시는 1장만 요청한 경우다.

```json
{
  "schema_version": 1, "command": "visual", "status": "ok", "elapsed_ms": 920,
  "video": {"url":"https://www.youtube.com/watch?v=example0001","duration_sec":60},
  "mode":"stream-capture", "run_dir":"C:/work/run1",
  "transcript":null,
  "visual":{
    "kind":"stream-capture", "start_sec":42, "end_sec":46,
    "profile":"zoom", "width":640, "stream_height":720, "grid":"2x2",
    "requested":1, "captured":1, "interval_sec":4,
    "sheets":["C:/work/run1/sheet-01.jpg"],
    "cells":[{"index":0,"target_sec":42,"sheet":0,"cell":0}]
  },
  "errors":[]
}
```

- `mode`는 통합 시 요청 모드, 시각 단독이면 선택한 경로, 전사 단독이면 `null`이다. `transcript`는 성공 시 `{"source":"manual","language":"ko","path":"C:/work/run1/transcript.txt"}`다. 출처는 `manual|auto|whisper`, 모르는 언어와 길이는 `null`이다.
- 수동·자동 자막에서는 `transcript.timing_path`가 `transcript.tsv`를 가리킨다. 첫 줄은 `start_sec`, `end_sec`, `text` 열 이름이다. 정제 본문에서 관심 표현을 찾은 후 해당 행의 초 단위 시각으로 화면을 대조한다. Whisper 전사에는 이 필드가 없다.
- 보드는 `visual.kind = fast-storyboard`와 `sprites` 배열을 쓴다. [보드 계약](../06_storyboard/CONTEXT.md)을 따른다. 미실행 또는 실패한 결과는 `null`이다. 실패 원인은 `errors`에만 둔다.
- `ok`는 종료 0, 일부 유효한 결과가 있는 `partial`은 종료 2, 유효 결과가 없는 `error`는 종료 1이다. 검색 결과 0건은 `ok`다. 오류 한 건의 예는 `{"stage":"visual","code":"RANGE_UNSUPPORTED","message":"구간 요청을 지원하지 않습니다."}`다. 표준 오류에만 의존하지 않는다.
- 통합 실행은 같은 JSON을 작업 폴더의 `manifest.json`에도 저장한다. 원본 영상, 임시 직링크, 대용량 원시 메타데이터, 자막 전문과 이미지 바이트는 응답에 넣지 않는다.
