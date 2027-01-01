---
type: stage
stage: 05
---
# 05 자막 부재 시에만 로컬 전사

## Inputs

- Working (이번 작업) `../04_captions/handoff.md`, `../04_captions/check.md`
- Reference (공통 기준) `../_shared/cli.md`, `../_shared/portable.md`

선행 인계가 없거나 판정이 통과가 아니면 멈춘다. 다른 단계의 작업 기록은 미리 읽지 않는다.

## Process

1. 수동 성공·자동 성공·자막 조회 실패에서는 오디오 호출 0회, 부재 확정에서만 1회라는 검사부터 만든다.
2. 부재 확정 시에만 모델과 실행 파일을 확인한다. `yt-dlp --ignore-config --no-playlist -f bestaudio -o - URL`의 표준 출력을 FFmpeg 입력에 연결한다. 오디오 전용 형식이 없으면 종료한다. 합본 영상으로 대체하지 않는다.
3. `ffmpeg -nostdin -n -i pipe:0 -vn -ar 16000 -ac 1 -c:a pcm_s16le audio.wav`로 변환한다. 두 프로세스의 종료를 모두 확인한 뒤 `whisper-cli -m MODEL -f audio.wav -l auto -otxt -of speech`로 로컬 전사한다. 파일명은 고유 작업 폴더 기준이다.
4. 텍스트가 실제로 있을 때만 정제해 동일한 본문 형식으로 반환한다. 무음, 모델 부재, 오디오 없음, 전사 실패는 구분한다. 중간 오디오의 위치를 기록하고 원본이나 기존 파일을 덮어쓰지 않는다.

## Outputs

루트 기준 `src/stt.rs`와 전사 분기를 연결한다. 사용 모델, 오디오 형식, 호출 횟수 및 전사 검사 결과를 `handoff.md`에 인계한다.

## Check

검증자가 `& .\.tools\build.ps1 -Action test -Case stt`로 분기별 호출 횟수 및 직접 준비한 발화 표본의 WAV 헤더와 실제 Whisper 출력을 확인한다. 16 kHz, 단일 채널, 16비트 PCM과 식별 가능한 발화가 확인되어야 한다. 판정은 `check.md`에 남긴다.
