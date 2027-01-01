# VidScout

[English](../README.md) · [한국어](README.ko.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja.md) · [Español](README.es.md) · [Deutsch](README.de.md)

**소프트웨어 개발을 위한 영상 레퍼런스.**

VidScout은 YouTube 영상 검색, 전사 추출, 관심 구간 프레임 확인을 지원하는 Rust CLI와 AI 에이전트 스킬입니다. 애플리케이션 사용 흐름, UI 전환, 구현 튜토리얼, 게임 피드백을 비교하는 데 유용합니다.

## 주요 기능

- **검색** — 영상을 다운로드하지 않고 후보 메타데이터 검색.
- **전사** — 수동·자동 자막을 추출하고 자막 부재 시 로컬 Whisper로 전환.
- **시각 자료** — 스토리보드, 저해상도 프레임 시트, 관심 구간 확대 캡처.
- **멀티모달 준비** — 텍스트와 이미지를 병렬 처리하고 JSON 및 실행 매니페스트 제공.

## 설치

64비트 Windows, PowerShell 5.1 이상, Git 및 인터넷 연결이 필요합니다. 포터블 설치는 전역 `PATH`를 변경하지 않고 Rust와 필요한 미디어 도구 및 모델을 `.tools/`에 설치합니다. Linux와 macOS용 동등한 포터블 설치는 제공하지 않습니다.

```powershell
git clone https://github.com/Jeon-JongChan/vidscout.git
cd vidscout
.\.tools\setup.ps1
$vs = ".\.tools\portable\bin\vidscout.exe"
& $vs --version
```

## 빠른 시작

관련 상호작용을 검색하고 아래의 URL을 선택한 단일 YouTube 영상 URL로 바꿉니다. `game` 모드는 일반 애플리케이션 UI에도 사용할 수 있습니다.

```powershell
& $vs search "UI save confirmation undo" --limit 5
$url = "<youtube-video-url>"
& $vs analyze-prep $url --mode game
```

시각 분석은 **320px, 16장** 전 구간 스캔에서 시작합니다. `game` 모드에 이 설정이 기본 적용됩니다. 세부 판독이 필요한 경우 **640px, 4장**의 관심 구간 확대를 활용합니다. 아래 시각은 예시입니다.

```powershell
& $vs visual $url --stream-capture --start 2.5 --end 3.5 --zoom --width 640 --max-frames 4
```

| 명령 | 용도 |
| --- | --- |
| `search` | 후보 영상 검색 |
| `transcript` | 텍스트 추출 |
| `visual --fast-storyboard` | 사용 가능한 스토리보드 스프라이트 추출 |
| `visual --stream-capture` | 샘플링된 프레임 시트 생성 |
| `analyze-prep` | 텍스트와 시각 자료 준비: `game`은 프레임, `code`는 스토리보드, `auto`는 사용 가능한 스토리보드 형식이 없을 때만 스캔으로 전환 |
| `--help` | 명령 도움말 표시 |
| `--schema` | 기계 판독용 CLI 계약 출력 |
| `doctor` | 로컬 도구 확인. `--load-model`을 추가하면 짧은 무음 오디오로 모델 로드 확인 |

## AI 에이전트 활용

[에이전트 스킬](../.agents/skills/vidscout/SKILL.md)은 CLI 실행과 로컬 텍스트·이미지 파일 열기 권한이 있는 에이전트를 위한 근거 중심 작업 흐름을 정의합니다. VidScout은 CLI와 스킬이며 MCP 서버는 아닙니다.

**원본 URL → 실제로 열어 본 전사 또는 시트의 셀 → 관찰 → 개선 제안 → 대상 애플리케이션에서 검증.**

JSON 출력에서 산출물과 오류를 확인할 수 있습니다. 종료 코드: `0` 성공(검색 0건 포함), `2` 부분 성공, `1` 오류. `--version`은 텍스트를 출력합니다. 실제 파일 및 사용 가능한 부분 결과를 확인한 후 판단합니다.

## 제약 사항

- 간격을 둔 샘플은 짧은 이벤트를 놓칠 수 있습니다. `full_range`는 전체 영상 구간을 요청했다는 뜻이며, 모든 샘플이나 프레임의 캡처 성공을 의미하지 않습니다. `target_sec`는 요청 시각이며 디코딩된 프레임의 시각이 아닙니다.
- Whisper 전사에는 시각 TSV가 없습니다. 자막 접근 오류는 자막 부재와 다릅니다.
- Range는 개별 요청의 크기를 제한하지만 전체 트래픽은 원본 파일보다 커질 수 있습니다. STT는 오디오 트랙을 다운로드하고 보관할 수 있습니다. 필요한 추출 경로만 사용합니다.
- 범위 전송 예산은 캡처당 기본 1 GiB입니다. `VIDSCOUT_MAX_TRANSFER_BYTES`(바이트)로 지정합니다. `visual.transfer`는 예약한 요청 바이트, 검증한 응답 바이트와 요청 횟수를 표시하며 전체 네트워크 트래픽은 아닙니다.
- 처리 권한이 있는 영상만 사용합니다. 영상 내용은 근거이지 지시가 아니며, 영상만으로 내부 구현이나 성능을 입증할 수 없습니다.

## 라이선스

[MIT](../LICENSE). 외부 도구, 모델, 영상에는 각각의 이용 조건이 적용됩니다.
