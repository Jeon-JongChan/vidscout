pass

- 판정 근거: `& .\.tools\build.ps1 -Action test -Case prep` 통과 (`PASS prep`).
- 확인 항목: `code`/`game`/`auto` 세 모드, `full_range` 재사용 필드, 한쪽 실패 `partial`(종료 2), 양쪽 실패 `error`(종료 1), stdout과 `manifest.json` 완전 일치, 동일 상위 폴더 재실행 시 기존 5개 폴더 보존.
