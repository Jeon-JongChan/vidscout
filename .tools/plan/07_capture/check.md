pass

- 판정 근거: `test_capture.ps1`(`UNIT_TEST_OK`, `PASS capture`) 및 `test_real.ps1`(`REAL_CAPTURE_*_OK`, `REAL_ZOOM_OK`) 실측 통과.
- 실측 확인: 실제 `ffmpeg.exe 9.1`로 생성한 16:9·9:16·4:3 MP4에 대해 로컬 HTTP 206 Range 서버 경유 선행 `-ss` 캡처, `drawtext`, `tile=4x4`/`2x2` 합성 후 실제 JPEG 픽셀 크기 모두 `1280x720` 확인.
