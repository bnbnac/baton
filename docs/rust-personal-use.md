# Rust Baton 개인 사용 안내

2026-10-29. 목적은 개인 사용이다. 정식 Phase 5 인수는 미완료이며 [README의 알려진 문제](../README.md)를 먼저 확인한다.

**2026-10-30 안내 갱신:** 아래 새 ZIP은 커밋 `edacf24`에서 앱과 어댑터를 함께 빌드했으며 [세션 알림 순서 역전 수정](testing/rust-session-snapshot-ordering.md)을 포함한다. 기존 이름의 ZIP은 보존하지만 수정이 없으므로 새 파일을 사용한다.

## 사용할 파일

아래 ZIP·실행 파일과 `artifacts/` 증거는 이 작업 PC에만 보관하며 Git에 커밋하거나 push하지 않는다. GitHub에서 문서를 열면 해당 로컬 파일 링크는 사용할 수 없다. 저장소를 clone한 것만으로 이 패키지를 받는 것은 아니다.

- 로컬 ZIP: [Baton-personal-edacf24-windows-x64.zip](../artifacts/baton-personal-edacf24-20261029/Baton-personal-edacf24-windows-x64.zip).
- 압축 해제 검증 및 사용 폴더: [baton.exe](../artifacts/baton-personal-edacf24-20261029/ready/baton.exe), [baton-adapter.exe](../artifacts/baton-personal-edacf24-20261029/ready/baton-adapter.exe).
- 파일 무결성: 같은 폴더의 `manifest.json`. `candidate_unaccepted`는 정식 인수 미완료라는 뜻이며 사용을 금지하는 표시는 아니다.

두 실행 파일은 커밋 `edacf24de540dc183999633c41d767e67620133f`의 archive에서 Windows x64 release로 빌드했다. 미커밋 Cargo 변경과 미완성 fuzz는 포함하지 않았다. 기존 의존성·빌드 캐시는 재사용했으므로 깨끗한 Windows 환경 인수와는 다르다. ZIP SHA256은 `aa3bab314fc63975a01b0e4ff30d29ff0d1431b78c61c2d796928413c85632f8`이다. [빌드·패키지 점검 기록](testing/rust-personal-use-check.md)에 출처와 한계를 기록한다. 이전 후보의 2시간 A/B 결과를 새 바이너리의 시험 결과로 취급하지 않는다.

## 실행

1. Windows x64에서 ZIP 전체를 쓰기 가능한 새 폴더에 해제한다. 위 `ready` 폴더를 그대로 써도 된다. 실행 중인 앱의 폴더에 덮어쓰지 않는다.
2. WebView2 Runtime과 Microsoft Visual C++ x64 Runtime이 필요하다. 설치·업데이트는 자동 수행하지 않는다. 앱 실행을 위해 Rust/Cargo·Node·.NET SDK를 설치할 필요는 없다. 깨끗한 Windows VM 인수를 완료했다는 뜻은 아니다.
3. `baton.exe`를 일반 사용자 권한으로 실행한다. 같은 Windows 사용자의 Rust Baton은 한 인스턴스만 사용한다.
4. MCP 하네스의 stdio 명령을 이 폴더의 `baton-adapter.exe` **절대 경로**로 지정한다. 인자는 없다. 앱과 같은 Windows 사용자로 실행한다. 기존 하네스 설정은 먼저 보관하며 이 작업에서 자동 변경하지 않는다. 상세 형식은 [Rust 하네스 안내](rust-harness-setup.md)를 따른다.
5. 작업이 없는 시험용 SSH 세션을 연결한다. 비밀번호·개인키 암호·MFA는 앱에서 직접 입력하고 서버 지문을 신뢰할 수 있는 경로로 대조한다.
6. 앱에서 대상 MCP 연결을 확인하고 세션을 전달한다. 사용자 회수는 이후 권한을 회수하는 동작이지 이미 실행된 명령의 취소가 아니다. 회수 경계의 미수신 출력 꼬리는 폐기될 수 있다.
7. 사용을 마치면 SSH 세션과 앱 창을 정상 종료한다. 재실행 시 이전 세션이나 명령을 자동 복원·재전송하지 않는다.

## 10~15분 직접 점검

아래 항목은 실제 사용자가 확인해야 하며 자동화가 키를 주입한 결과로 물리 IME 통과를 대신하지 않는다.

- [ ] 평소 배율에서 창·탭·터미널을 사용할 수 있다.
- [ ] 한글 조합·영문·붙여넣기·선택/복사가 의도대로 동작한다.
- [ ] 시험용 SSH에서 `printf 'BATON_PERSONAL_OK\n'` 같은 무해한 명령의 출력을 확인한다.
- [ ] 사용하는 하네스에서 올바른 연결·세션을 확인하고 전달 후 명령·출력을 확인한다.
- [ ] 사용자 회수 후 직접 입력할 수 있고 에이전트의 옛 권한 요청은 거부된다.
- [ ] SSH 종료·새 연결, 앱 종료·재실행이 동작한다.

아직 체크되지 않은 항목은 실패가 아니라 직접 확인 전이다. 완료되지 않은 점검을 통과로 표시하지 않는다. 결과는 [개인 사용 패키지 점검 기록](testing/rust-personal-use-check.md)에 따로 남긴다.

## 에이전트 작업 기록

왼쪽 목록 아래 `에이전트 작업 기록 저장`을 켜면, 셸을 에이전트에 전달한 때부터 회수하거나 연결이 끝날 때까지의 입력과 출력이 텍스트 파일로 남는다. 처음에는 꺼져 있고, 켠 상태는 앱을 다시 시작해도 유지된다. 사용자가 직접 제어하는 동안의 입력과 출력은 저장하지 않는다.

- 위치: `%LOCALAPPDATA%\Baton\logs`. `기록 폴더 열기`로 연다. 셸 하나에 파일 하나이고 50 MB가 넘으면 다음 파일로 이어진다.
- 보관: 30일이 지났거나 전체가 500 MB를 넘으면 오래된 파일부터 지운다. 앱을 시작할 때와 새 기록 파일을 만들 때 정리한다. 쓰는 중인 파일과 다른 이름의 파일은 지우지 않는다.
- 읽는 법: `===` 줄은 제어 시작과 끝, `[입력 …]` 줄은 에이전트가 보낸 입력과 전달 결과, `| `로 시작하는 줄은 셸 출력이다. `전달됨`은 터미널까지 갔다는 뜻이며 명령이 성공했다는 뜻이 아니다.
- `[기록 누락]`은 저장이 밀려 일부가 빠졌다는 표시다. 저장에 실패하면 화면에 `기록을 저장하지 못했습니다`가 나오고, 다음에 전달할 때 새 파일로 다시 시도한다. 셸은 어느 경우에도 계속 동작한다.

한계:

- 출력에 섞인 비밀 값이 그대로 남는다. `clear`로 지워도 파일에는 남는다.
- 같은 Windows 계정으로 실행되는 다른 프로그램은 파일을 읽을 수 있다. PC 파일을 읽는 다른 Claude 세션도 포함된다.
- PC가 꺼지거나 앱이 강제 종료되면 쓰지 못한 마지막 내용은 사라지고 누락 표시도 남지 않는다. 이때 파일은 `에이전트 제어 끝` 줄 없이 끝난다.
- tmux, vim 같은 전체 화면 프로그램은 화면을 다시 그릴 때마다 같은 내용과 빈 줄이 되풀이된다.
- 변조 방지 장치가 아니다. 파일을 고친 흔적은 남지 않는다.

## 출력이 많을 때

- 화면보다 빠르게 쏟아지는 출력은 원격 명령을 늦춰 가며 모두 표시합니다. 에이전트가 실행한 명령도 화면 속도에 맞춰 느려집니다.
- Ctrl+C는 바로 전송되지만, 이미 받은 출력을 다 그린 뒤에 프롬프트가 나옵니다. `yes`처럼 짧은 줄이 쏟아지면 몇 초 걸릴 수 있습니다.
- 출력이 밀려 있는 동안과 그 뒤 2초쯤은 에이전트에 전달할 수 없습니다. 사용자 제어 중에 나온 출력이 에이전트에 공개되지 않게 하기 위해서입니다.
- 화면이 10초 동안 전혀 진행하지 못하면 셸을 닫고 이유를 표시합니다.

## 문제가 발생하면

발생 시각, 앱/어댑터 파일 해시, Windows·WebView·하네스 버전, 오류 문구, 직전에 한 동작을 남긴다. 비밀번호·endpoint secret·터미널 원문 전체를 복사하지 않는다. 연결 실패 시 다른 작업 중인 앱을 종료하거나 endpoint 파일을 임의 삭제하지 않는다. 시간에 따라 메모리가 늘면 출력량·세션 수·동작을 함께 기록한다. 같은 성공 시험을 무작정 반복하지 않는다.

## 병합 후 로컬 업데이트

PR을 `main`에 병합한 뒤 로컬 실행 파일을 새 빌드로 바꾸는 절차다. 위 ZIP 방식과 달리 커밋마다 폴더 경로가 바뀌지 않고 worktree를 정리해도 사라지지 않는다.

```powershell
git switch main; git pull --ff-only   # 또는 HEAD가 origin/main과 같은 상태
powershell -NoProfile -File rust/scripts/install-local.ps1 -DryRun   # 먼저 검사와 계획만 확인
powershell -NoProfile -File rust/scripts/install-local.ps1
```

Windows PowerShell 5.1(`powershell.exe`)에서 확인했다(PowerShell 7은 시험하지 않음). 2026-11-10 PR 14 병합 커밋(9c019f4)으로 실제 실행해 설치, 해시 검증, `current` junction 이동을 확인했다.

### 사전 조건

- `baton.exe`와 `baton-adapter.exe`가 실행 중이 아니어야 한다. 실행 중이면 스크립트는 프로세스를 종료하지 않고 PID와 경로를 출력한 뒤 중단한다. 앱을 닫고, 어댑터를 쓰는 Claude 세션도 종료한다. Claude Desktop은 어댑터를 세션마다 띄우지 않고 클라이언트 종류당 하나를 띄워 여러 세션이 공유하므로, 새 어댑터를 쓰려면 Desktop을 다시 시작해야 한다. 세션 사이의 구분은 어댑터 프로세스가 아니라 각 호출의 `agent_key`가 한다([agent_key 지침](agent-guide.md)).
- `HEAD`가 `origin/main`과 같고 추적 파일에 변경이 없어야 한다.
- Node, Rust stable 툴체인(`x86_64-pc-windows-msvc`), 오프라인 npm/Cargo 캐시가 있어야 한다. `rust/app/node_modules`가 없으면 `npm ci --offline`을 실행한다. 처음 빌드는 몇 분 걸린다.

### 하는 일

1. 실행 중 프로세스와 `main` 최신 여부를 확인한다.
2. `npm run build` 후 앱(`desktop,tauri/custom-protocol`)과 어댑터를 `cargo +stable build --release --target x86_64-pc-windows-msvc --offline --locked`로 빌드한다.
3. `%LOCALAPPDATA%\Baton\versions\<커밋 짧은 해시>\`에 `baton.exe`, `baton-adapter.exe`, `manifest.json`을 복사하고 SHA256을 검증한다. 같은 해시의 폴더가 이미 있고 manifest와 일치하면 빌드를 건너뛴다.
4. `%LOCALAPPDATA%\Baton\current` junction을 새 버전 폴더로 옮긴다.
5. 최근 3개(`-Keep`으로 변경)를 제외한 오래된 버전 폴더를 지운다. 현재·직전 버전과 실행 중인 파일이 들어 있는 폴더는 건드리지 않는다.
6. 하네스 설정에 넣을 어댑터 경로를 출력한다.

`-DryRun`(또는 `-WhatIf`)은 1번과 계획 출력만 하고 빌드·복사·junction·삭제를 하지 않는다. 단 `git fetch origin main`은 수행한다.

### 하네스 설정과 재시작

스크립트는 하네스(MCP 클라이언트) 설정을 바꾸지 않는다. 어댑터 명령을 `%LOCALAPPDATA%\Baton\current\baton-adapter.exe`의 절대 경로로 한 번 지정하면 이후 업데이트에서 설정을 다시 바꿀 필요가 없다. 앱은 `current\baton.exe`로 실행한다. 새 어댑터는 이미 떠 있는 Claude 세션에 적용되지 않으므로 세션을 다시 시작해야 하며, 앱과 어댑터는 같은 빌드끼리 쓴다.
