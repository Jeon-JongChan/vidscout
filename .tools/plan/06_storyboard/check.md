pass

- 판정 근거: `& .\.tools\build.ps1 -Action test -Case storyboard` 통과 (`PASS storyboard`).
- 확인 항목: 두 보드 중 저비용(`sb1`)만 선택·요청, `sprite-001.jpg`/`sprite-002.jpg` 순서·시간 범위(`0..20`, `20..60`) 일치, 보드 부재 시 `BOARD_UNAVAILABLE`(종료 1).
