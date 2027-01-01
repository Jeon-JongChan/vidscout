---
type: handoff
stage: "05 자막 부재 시에만 로컬 전사"
---
# 05 자막 부재 시에만 로컬 전사 구현 인계

- 확인한 입력: `.docs/04_captions/handoff.md`, `.docs/04_captions/check.md`(`pass`), `.docs/_shared/cli.md`, `.docs/_shared/portable.md`.
- 생성·변경한 파일:
  - `src/process.rs`: `CommandExecutor::run_pipe` 및 `ExecOptions.cwd` 추가.
  - `src/config.rs`: `WhisperModel` 기본 경로를 `..` 없는 `../models/ggml-base.bin` 정규 경로로 해석.
  - `src/stt.rs`: `transcribe_audio` 구현. `yt-dlp -f bestaudio -o - | ffmpeg -vn -ar 16000 -ac 1 -c:a pcm_s16le audio.wav` → `whisper-cli` 실행 시 `cwd=model_dir` + `-m ggml-base.bin`으로 한글·공백 경로 호환성 확보.
  - `.tools/.test/test_stt.ps1`, `.tools/.test/test_real.ps1`: 분기별 호출 횟수 검증 및 실제 `ffmpeg.exe` + `whisper-cli.exe` + `ggml-base.bin` 실측 전사 검증.
- 검사 결과(모의 + 실측):
  - `& .\.tools\build.ps1 -Action test -Case stt` → `PASS stt`.
  - `& .\.tools\build.ps1 -Action test -Case real` → 한글·공백 경로 재배치 번들에서 `REAL_STT_OK: sr=16000 ch=1 bps=16 text='헬로~ 테스팅 실드 페리 피드백 123'` 실측 통과.
- 남은 제약: 없음.
