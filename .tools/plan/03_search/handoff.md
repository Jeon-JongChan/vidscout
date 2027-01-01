---
type: handoff
stage: "03 키워드에서 영상 후보 얻기"
---
# 03 키워드에서 영상 후보 얻기 구현 인계

- 확인한 입력: `.docs/02_cli/handoff.md`, `.docs/02_cli/check.md`(`pass`), `.docs/_shared/cli.md`.
- 생성·변경한 파일:
  - `src/search.rs`: `run_search`, `parse_search_json`. `yt-dlp --ignore-config --flat-playlist --skip-download --dump-single-json "ytsearchN:query"` 단일 호출, UTF-8 BOM 제거, `title`/`view_count`/`duration_sec`/`url` 정규화, ID 기반 URL 보완, 미상 수치 `null` 유지.
  - `.tools/.test/test_search.ps1`: 60초·10,800초 영상, `view_count: null`, ID 기반 URL, 빈 배열 `ok`, 호출 횟수 1회 검증.
- 다음 단계 호출 함수: `search::run_search(query, limit, &cfg, &exec, elapsed_ms) -> SearchResponse`.
- 검사 결과(모의): `& .\.tools\build.ps1 -Action test -Case search` → `PASS search`. 요청당 `yt-dlp` 호출 1회, 미디어 전송 0회, BOM 포함 UTF-8 JSON 정상 파싱 확인.
- 남은 제약: 없음.
