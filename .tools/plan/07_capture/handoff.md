---
type: handoff
stage: "07 저해상도 스캔과 부분 확대 구현"
---
# 07 저해상도 스캔과 부분 확대 구현 인계

- 확인한 입력: `.docs/06_storyboard/handoff.md`, `.docs/06_storyboard/check.md`(`pass`), `.docs/_shared/cli.md`, `.docs/_shared/capture.md`.
- 생성·변경한 파일:
  - `src/capture.rs`: `resolve_capture_plan`, `format_timestamp`, `run_stream_capture`, `capture_frames_parallel`(최대 4 작업자), `capture_single_frame`(선행 `-ss`, 비율 보존 축소+여백+`drawtext`), `compose_sheet`(단일 JPEG `-q:v 6`/`3`), 단위 테스트 2건.
  - `.tools/.test/test_capture.ps1`, `.tools/.test/test_real.ps1`: 단위 테스트 + HTTP 206/200 프로브 + 실제 `ffmpeg.exe 9.1` 기반 16:9·9:16·4:3 MP4 스캔 및 2~6초 `zoom` 시트 픽셀 크기 실측.
- 검사 결과(실측):
  - `& .\.tools\build.ps1 -Action test -Case capture` → `UNIT_TEST_OK`, `PASS capture`.
  - `& .\.tools\build.ps1 -Action test -Case real` → 실제 `ffmpeg.exe` 생성 시트 크기 실측:
    - 16:9 스캔: `1280x720`, 117,485 bytes
    - 9:16 세로 스캔: `1280x720`, 105,526 bytes
    - 4:3 스캔: `1280x720`, 136,211 bytes
    - 2~6초 `zoom`(640px, 2×2, `-q:v 3`): `1280x720`, 64,987 bytes
- 남은 제약: 없음.
