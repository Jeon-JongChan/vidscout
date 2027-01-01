pass

- 판정 근거: `test_stt.ps1`(`PASS stt`) 및 `test_real.ps1`(`REAL_STT_OK`) 실측 통과.
- 실측 확인: 한글·공백 경로 재배치 번들에서 실제 `ffmpeg.exe 9.1` 16kHz/1ch/16-bit PCM WAV 변환 및 실제 `whisper-cli.exe b5907` + `ggml-base.bin` 로컬 전사(`헬로~ 테스팅 실드 페리 피드백 123`) 확인.
