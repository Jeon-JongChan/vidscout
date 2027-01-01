---
type: specification
---
# Windows 포터블 배치와 빌드 경계

아래는 구현 시 만들 위치다. 기존 설치 도구를 읽고 재사용 가능성을 먼저 확인한다. 여기 적힌 경로가 현재 존재한다고 가정하지 않는다.

| 저장소 기준 경로 | 역할 |
|---|---|
| `src/`, `Cargo.toml`, `Cargo.lock` | Rust 소스, 매니페스트, 버전 관리할 의존성 잠금 파일 |
| `.cargo/config.toml` | 직접 Cargo를 실행할 때에도 적용할 기본 target 경로 설정 |
| `.tools/.build/` | 기존 포터블 설치 도구와 전용 Rust 도구 체인 |
| `.tools/build.ps1` | 세션 환경을 격리하고 빌드·검증을 실행하는 진입점 |
| `.tools/target/`, `.tools/tmp/`, `.tools/cache/` | Cargo 결과, 임시 파일, 도구 캐시 |
| `.tools/.test/` | 테스트 전용 소스·표본·가짜 실행 파일·검증 기록 |
| `.tools/portable/bin/`, `.tools/portable/models/` | 이동 가능한 실행 파일·필요 DLL·폰트 및 로컬 모델 |
| `.tools/runs/` | 저장소 안에서 실행할 때의 기본 분석 작업 위치 |
| `.agents/skills/vidscout/SKILL.md` | 구현 마지막 단계에 등록할 프로젝트 스킬 |

## 한 곳에서 결정할 사항

1. 빌드 진입점은 스크립트 위치에서 루트를 계산한다. 자식 프로세스에만 `CARGO_HOME`, `RUSTUP_HOME`, `CARGO_TARGET_DIR`, `TEMP`, `TMP`, `TMPDIR`을 지정한다. 기존 빌드 키트의 실제 홈 위치를 사용하고 외부로 연결된 경로는 거절한다. 호스트 도구 체인이 필요한 경우 의존성을 기록한다.
2. 빌드, 테스트, 릴리스 복사 전 실제 목적지를 검증한다. 기존 파일 덮어쓰기, 삭제, 권한 변경, 외부 전송은 대상과 이유를 제시하고 명시적 승인을 받는다. 전역 PATH나 프로필은 바꾸지 않는다. 생성한 캐시·모델·바이너리는 버전 관리 대상에서 제외한다. 테스트 소스는 보존한다.
3. 런타임 경로는 `src/config.rs`에서 한 번 결정한다. 환경변수 `VIDSCOUT_YTDLP`, `VIDSCOUT_FFMPEG`, `VIDSCOUT_WHISPER`, `VIDSCOUT_WHISPER_MODEL`이 우선이다. 명시한 경로가 잘못되면 해당 기능에 오류를 돌려준다. 미지정이면 실행 파일 옆의 `yt-dlp.exe`, `ffmpeg.exe`, `whisper-cli.exe`와 `../models/ggml-base.bin`을 쓴다.
4. 기능을 쓸 때 필요한 도구만 확인한다. 자막이 있으면 Whisper나 모델이 없어도 된다. 이동한 배포본의 기본 작업 위치는 실행 파일 기준 `../../runs/`가 프로젝트 안일 때만 사용한다. 독립 배포본은 `--out`을 지정하거나 배포 폴더 안 `runs/`를 쓴다.
5. CLI는 외부 도구를 인자 배열로 호출한다. 셸 문자열 조합, 임의 설정 파일 자동 로드, 전체 환경 덤프를 피한다. 진단에서 서명 URL·쿠키를 가린다. 제한 시간 초과 시 자식까지 종료하고 실패 단계와 종료 코드를 보존한다.
