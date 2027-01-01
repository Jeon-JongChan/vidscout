---
type: handoff
stage: "06 스토리보드 스프라이트만 확보"
---
# 06 스토리보드 스프라이트만 확보 구현 인계

- 확인한 입력: `.docs/05_stt/handoff.md`, `.docs/05_stt/check.md`(`pass`), `.docs/_shared/cli.md`.
- 생성·변경한 파일:
  - `src/storyboard.rs`: `fetch_storyboard` 구현. 공유 `VideoMetadata` 사용, `면적 × 조각 수` 기반 저비용 보드 1종 선택(ID 추측 금지), 스프라이트 이미지(`sprite-001.jpg` 등) 저장, `start_sec`/`end_sec`/`approximate` 매핑, `Unavailable`과 `Error` 구분.
  - `src/main.rs`: `VisualMode::FastStoryboard` 분기 연결.
  - `.tools/.test/test_storyboard.ps1`: 고비용(`sb0`) vs 저비용(`sb1`) 선택, 요청 로그 확인, 보드 부재(`BOARD_UNAVAILABLE`) 검증.
- 다음 단계 호출 함수: `storyboard::fetch_storyboard(&meta, &run_dir, &cfg, &exec) -> StoryboardOutcome`.
- 검사 결과(모의 HTTP 서버 실측): `& .\.tools\build.ps1 -Action test -Case storyboard` → `PASS storyboard`. `sb0` 요청 0회, `sb1` 2건만 요청 및 저장 확인.
- 남은 제약: 1초 목표는 실제 YouTube 네트워크 환경 실측 전이므로 미달성/미측정으로 남김.
