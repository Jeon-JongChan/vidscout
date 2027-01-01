---
type: handoff
stage: "01 빌드와 배포 경로 격리"
---
# 01 빌드와 배포 경로 격리 구현 인계

- 확인한 입력: `.tools/.build/rust.ps1`, `.docs/_shared/brief.md`, `.docs/_shared/portable.md`. Windows x64(10.0.26300), MSVC 링커 부재로 `-RustAbi gnu` 선택.
- 생성·변경한 파일:
  - `.gitignore`, `Cargo.toml`, `Cargo.lock`, `.cargo/config.toml`.
  - `.tools/build.ps1`: `-Action setup-tools|build|verify|test` 진입점. 빌드 시 `vidscout.exe`와 함께 `yt-dlp.exe`(2026.12.12), `ffmpeg.exe`(9.1 essentials), `whisper-cli.exe` + 필요 DLL(`b5907`), `models/ggml-base.bin`(141.1MB)을 `.tools/portable/`에 포터블 번들로 함께 구성. 자식 프로세스에만 격리 환경 적용.
  - `.tools/.test/test_portable.ps1`: 번들 전체 구성 확인, 환경 무변경, 한글·공백 경로 통째 복사 실행 검증.
- 다음 단계 호출 명령: `& .\.tools\build.ps1 -Action build`, `& .\.tools\build.ps1 -Action verify`, `& .\.tools\build.ps1 -Action test -Case portable`.
- 검사 결과(실측): `VERIFY_OK: vidscout 0.1.0 | yt-dlp 2026.12.12 | ffmpeg version 9.1-essentials_build | whisper-cli ok | model 141.1MB`, `PASS portable: vidscout 0.1.0`.
- 재현 버전: `rustc 1.101.0 (x86_64-pc-windows-gnu)`, `yt-dlp 2026.12.12`, `ffmpeg 9.1`, `whisper.cpp b5907`, `ggml-base.bin`.
