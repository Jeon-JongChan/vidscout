pass

- 판정 근거: `& .\.tools\build.ps1 -Action test -Case search` 통과 (`PASS search`).
- 확인 항목: 60초·10,800초 유지, 조회수 누락 `null`, 영상 ID→URL 보완, 빈 배열 `ok`(종료 0), 요청당 단일 `yt-dlp` 호출(`ytsearch5:...`).
