pass

- 판정 근거: `& .\.tools\build.ps1 -Action test -Case captions` 통과 (`PASS captions`).
- 확인 항목: 수동 우선 선택, 시간 중첩 어절 중복 제거 및 독립 반복 보존, 빈 수동→자동 폴백 및 HTML 엔티티 복원, `NO_CAPTIONS`(부재 확정)와 `HTTP_403`(접근 오류) 분리.
