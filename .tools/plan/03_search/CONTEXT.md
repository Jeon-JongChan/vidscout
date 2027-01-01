---
type: stage
stage: 03
---
# 03 키워드에서 영상 후보 얻기

## Inputs

- Working (이번 작업) `../02_cli/handoff.md`, `../02_cli/check.md`
- Reference (공통 기준) `../_shared/cli.md`

선행 인계가 없거나 판정이 통과가 아니면 멈춘다. 다른 단계의 작업 기록은 미리 읽지 않는다.

## Process

1. 길이가 다른 두 영상과 조회수 누락 및 빈 결과를 담은 표본으로 먼저 실패하는 검사를 만든다.
2. `yt-dlp --ignore-config --flat-playlist --skip-download --dump-single-json "ytsearch5:검색어"` 형태로 호출한다. 숫자는 검증된 limit으로 채운다. 검색어 전체를 단일 인자 안에 둔다.
3. 반환 순서대로 제목, 조회수, 길이와 영상 URL만 남긴다. URL이 없으면 유효한 영상 ID로 구성한다. 링크를 구성할 수 없는 항목은 사유를 남긴다. 미상 수치는 0으로 추정하지 않는다.
4. 후보마다 상세 조회를 추가하지 않는다. 검색 실패와 정상 빈 배열을 구분한다.

## Outputs

루트 기준 `src/search.rs`에 검색과 정규화를 구현한다. 반환 예시와 호출 횟수 검사 결과를 `handoff.md`에 인계한다.

## Check

검증자가 `& .\.tools\build.ps1 -Action test -Case search`로 60초·10,800초 영상이 모두 유지되고 조회수 누락은 null이며 빈 목록은 성공인지 확인한다. 요청마다 검색 도구 한 번, 미디어 전송 0회여야 한다. 판정은 `check.md`에 남긴다.
