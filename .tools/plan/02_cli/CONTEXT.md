---
type: stage
stage: 02
---
# 02 명령 입력과 외부 프로세스 경계 구현

## Inputs

- Working (이번 작업) `../01_portable/handoff.md`, `../01_portable/check.md`
- Reference (공통 기준) `../_shared/portable.md`, `../_shared/cli.md`

선행 인계가 없거나 판정이 통과가 아니면 멈춘다. 다른 단계의 작업 기록은 미리 읽지 않는다.

## Process

1. 먼저 `.tools/.test/`에 가짜 도구와 명령별 검사 진입점을 둔다. 이후 각 단계의 검사는 `& .\.tools\build.ps1 -Action test -Case 이름`으로 호출하도록 연결한다. 첫 검사에서 잘못된 옵션이 거절되지 않는 것을 확인한다.
2. 네 명령의 인자 타입과 출력 타입을 정의한다. 모드 충돌, 비정상 수치, 유효하지 않은 URL은 파일 생성과 도구 실행 전에 거절한다. 미구현 분기는 명시적 실패를 반환한다.
3. 경로 해석과 프로세스 실행을 분리한다. 실행기는 인자를 분리해 전달하고 stdout과 stderr를 동시에 읽되 크기를 제한한다. 제한 시간, 비정상 종료와 파싱 오류를 구분한다.
4. CLI 최상위에서 한 번만 직렬화한다. 결과 폴더는 새로 만들고 동일 경로가 이미 있으면 새 이름으로 재시도한다.

## Outputs

루트 기준 `src/main.rs`, `src/config.rs`, `src/process.rs`에 입력·설정·프로세스 경계를 둔다. 공용 호출 방식과 검사 결과를 `handoff.md`에 인계한다.

## Check

검증자가 `& .\.tools\build.ps1 -Action test -Case cli`로 모드 중복, 잘못된 URL, 한글 경로, 도구 시간 초과, 서명 URL이 담긴 오류를 확인한다. 각 응답이 JSON 한 건이고 잘못된 입력의 도구 호출이 0회이며 비밀값이 노출되지 않아야 한다. 판정은 `check.md`에 남긴다.
