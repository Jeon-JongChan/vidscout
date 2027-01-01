<p align="center">
  <img src="assets/banner.png" alt="vidscout banner" width="100%" />
</p>

# vidscout

**Fast Rust CLI & AI agent skill for YouTube video search and multimodal extraction**  
개발·게임 리서치용 고속 YouTube 영상 검색 및 멀티모달(자막 · 로컬 Whisper STT · 스토리보드 · 구간 스트리밍 프레임) 추출 Rust CLI와 AI 에이전트 스킬입니다.

---

## Features

- **Fast YouTube Search (`search`)** — 키워드 기반 영상 검색 및 구조화된 JSON 출력
- **Transcript & Local STT (`transcript`)** — 수동 자막 → 자동 자막 우선 추출 및 정제(`transcript.tsv` 타임스탬프 제공), 자막 부재 시 오디오 전용 다운로드 후 로컬 **Whisper STT** 폴백(다어절 효과음 필터링 포함)
- **Low-Bandwidth Visual Capture (`visual`)**
  - `--fast-storyboard`: 저비용 스토리보드 시트 빠른 추출
  - `--stream-capture`: 전용 루프백 HTTP 206 Range 프록시(256 KiB 단위 제한)와 **FFmpeg**를 결합해 전체 다운로드 없이 필요한 구간 프레임 시트만 스트리밍 캡처
  - `--zoom`: 전체 시트 확인 후 특정 구간(`--start`, `--end`)만 고해상도로 확대 캡처
- **Parallel Multimodal Prep (`analyze-prep`)** — 메타데이터 조회 후 텍스트(자막/STT)와 시각 자료(스토리보드/프레임 시트)를 병렬로 준비 (`auto` / `code` / `game` 모드)
- **AI Agent Skill Ready (`.agents/skills/`)** — Claude Code, Cursor, Codex, Antigravity 등 AI 코딩 에이전트가 영상 근거를 저비용·고속으로 탐색할 수 있는 스킬 구조 포함

---

## Pipeline

```mermaid
flowchart TD
    S[vidscout search] --> U[Select YouTube URL]
    U --> P[vidscout analyze-prep]
    P --> T[Manual / Auto Captions]
    T -->|Text available| X[Clean Transcript + TSV]
    T -->|Missing / Empty| W[Audio-only -> Local Whisper STT]
    W --> X
    P --> V{Visual Mode}
    V -->|game| C[HTTP 206 Range Stream Capture]
    V -->|code / auto| B[Fast Storyboard]
    B -->|No storyboard in auto| C
    B --> J[Structured JSON Output]
    C --> J
    X --> J
    J --> Z[Optional: visual --start/--end --zoom]
```

---

## Quick Usage

```powershell
# 1. Search videos
vidscout search "parry hit feedback" --limit 5

# 2. Extract captions or fallback to local Whisper STT
vidscout transcript "<youtube-url>" --out .tools/runs

# 3. Extract fast storyboard or low-bandwidth streamed frame sheet
vidscout visual "<youtube-url>" --fast-storyboard --out .tools/runs
vidscout visual "<youtube-url>" --stream-capture --width 320 --max-frames 16 --out .tools/runs

# 4. Zoom into a specific time range
vidscout visual "<youtube-url>" --stream-capture --start 42 --end 46 --zoom --width 640 --max-frames 4 --out .tools/runs

# 5. Parallel multimodal preparation (auto | code | game)
vidscout analyze-prep "<youtube-url>" --mode game --out .tools/runs
```

---

## Build & Test

```powershell
# Build release binary
cargo build --release

# Run Rust unit tests
cargo test

# Run regression & offline verification scripts
& .\.tools\build.ps1 -Action test -Case regression
& .\.tools\.test\test_real.ps1 -Offline
```

---

## Architecture

| Module | Role |
| :--- | :--- |
| `src/search.rs`, `src/metadata.rs` | YouTube 검색 및 영상 메타데이터 조회 |
| `src/captions.rs`, `src/stt.rs` | 수동/자동 자막 파싱, 타임스탬프 TSV 생성, 로컬 Whisper STT 및 효과음 필터링 |
| `src/storyboard.rs`, `src/capture.rs` | 저비용 스토리보드 생성 및 FFmpeg 프레임 시트 캡처 |
| `src/range.rs`, `src/http.rs` | HTTP 206 Range 프록시 및 전송량 제한 검증 |
| `src/prep.rs`, `src/cli.rs` | 병렬 `analyze-prep` 오케스트레이션 및 CLI 인터페이스 |
