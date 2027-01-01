pass

- 판정 근거: `& .\.tools\build.ps1 -Action test -Case cli` 통과 (`PASS cli`).
- 확인 항목: 공백 검색어·모드 충돌·재생목록/라이브/비-YouTube URL·스토리보드 전용 옵션 충돌 거절 및 도구 호출 0회, `signature=`/`sig=`/`token=` 마스킹, 제한 시간 초과 `TIMEOUT`, 단일 JSON 출력.
