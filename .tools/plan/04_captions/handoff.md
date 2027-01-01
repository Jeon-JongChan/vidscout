---
type: handoff
stage: "04 자막 우선순위와 중복 제거"
---
# 04 자막 우선순위와 중복 제거 구현 인계

- 확인한 입력: `.docs/03_search/handoff.md`, `.docs/03_search/check.md`(`pass`), `.docs/_shared/cli.md`.
- 생성·변경한 파일:
  - `src/http.rs`: HTTP(S) GET 및 `probe_range` 공용 모듈(`http://`는 `TcpStream`, `https://`는 `curl.exe` + `CommandExecutor`).
  - `src/metadata.rs`: `yt-dlp -J` 단일 조회 및 `VideoMetadata` 공유 모듈(BOM 제거 포함).
  - `src/captions.rs`: 수동→자동 우선순위, 언어 우선순위(`ko`→`en`→원본), VTT 파싱·엔티티 복원·시간 중첩 공통 어절 제거, `Found`/`Absent`/`Error` 3상태 구분.
  - `.tools/.test/test_captions.ps1`: 로컬 Python HTTP 서버 기반 수동 중첩 중복 제거, 빈 수동→자동 폴백, 둘 다 빈 `NO_CAPTIONS`, `HTTP_403` 검증.
- 다음 단계 호출 함수: `metadata::fetch_metadata`, `captions::extract_captions(&meta, &run_dir, &cfg, &exec) -> CaptionOutcome`.
- 검사 결과(모의 HTTP 서버 실측): `& .\.tools\build.ps1 -Action test -Case captions` → `PASS captions` ("지금 방패를" + "방패를 든다" → "지금 방패를 든다", 독립 "든다" 보존 확인).
- 남은 제약: 없음.
