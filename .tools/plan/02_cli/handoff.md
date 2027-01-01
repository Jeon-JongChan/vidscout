---
type: handoff
stage: "02 명령 입력과 외부 프로세스 경계 구현"
---
# 02 명령 입력과 외부 프로세스 경계 구현 인계

- 확인한 입력: `.docs/01_portable/handoff.md`, `.docs/01_portable/check.md`(`pass`), `.docs/_shared/portable.md`, `.docs/_shared/cli.md`.
- 생성·변경한 파일:
  - `src/types.rs`: 공통 JSON 응답(`SearchResponse`, `ArtifactResponse`, `StageError`, `ResponseStatus`)과 종료 코드 매핑(`0/2/1`).
  - `src/config.rs`: 런타임 경로·타임아웃·고유 작업 폴더 SPM(`RuntimeConfig`, `normalize_path`).
  - `src/process.rs`: 외부 프로세스 실행 SPM(`CommandExecutor` 심, `SystemProcessRunner`, 동시 유한 읽기, `taskkill /T /F` 시간 초과 종료, `redact_secrets`).
  - `src/cli.rs`: `search`/`transcript`/`visual`/`analyze-prep` 인자 파싱 및 부작용 전 사전 검증(`validate_youtube_url`).
  - `src/main.rs`: 최상위 단일 JSON 직렬화 및 명령 디스패치.
  - `.tools/.test/test_cli.ps1`: 가짜 `yt-dlp` 기반 CLI 경계·마스킹·타임아웃 검증.
- 다음 단계 호출 방식: `cfg.resolve_tool(ToolKind::YtDlp, stage)`, `exec.run(&path, &args, &ExecOptions::new(cfg.timeout))`, `emit_json`.
- 검사 결과(모의): Stage 01 골격에서 실패 확인 후 `& .\.tools\build.ps1 -Action test -Case cli` 실행 → `PASS cli`. 잘못된 입력 도구 호출 0회, 서명 URL 비노출, 타임아웃 `TIMEOUT` 반환, 한글 경로 정상 JSON 확인.
- 남은 제약: `transcript`, `visual`, `analyze-prep` 분기는 명시적 `NOT_IMPLEMENTED` 반환(후속 단계에서 구현).
