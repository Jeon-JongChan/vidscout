---
type: handoff
stage: "08 하나의 실행 결과로 통합"
---
# 08 하나의 실행 결과로 통합 구현 인계

- 확인한 입력: `.docs/07_capture/handoff.md`, `.docs/07_capture/check.md`(`pass`), `.docs/_shared/cli.md`, `.docs/_shared/capture.md`.
- 생성·변경한 파일:
  - `src/prep.rs`: `run_analyze_prep` 구현. 메타데이터 1회 공유, 단일 작업 폴더, 텍스트(자막→부재 시 STT)와 시각(`code`=보드, `game`=전체 스캔, `auto`=보드 우선·부재 시 전체 스캔) 조합, 파일 비어 있지 않음 검증, 동일 JSON 문자열로 stdout 및 `manifest.json` 동시 기록(쓰기 실패 시 `error` 격하).
  - `src/main.rs`: `CliCommand::AnalyzePrep` 연결.
  - `.tools/.test/test_prep.ps1`: `code`/`game`/`auto` 폴백, 부분 실패(종료 2), 양쪽 실패(종료 1), stdout/`manifest.json` 일치, 5개 고유 폴더 보존 검증.
- 다음 단계 호출 명령: `vidscout analyze-prep <url> --mode code|game|auto --out <dir>`.
- 검사 결과(모의): `& .\.tools\build.ps1 -Action test -Case prep` → `PASS prep`.
- 남은 제약: 없음(실제 외부 도구 미설치로 모의 HTTP/도구 검증 기준).
