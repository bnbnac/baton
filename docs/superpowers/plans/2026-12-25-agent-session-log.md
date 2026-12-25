# 에이전트 작업 기록 저장 구현 계획

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 에이전트가 셸을 제어하는 동안의 출력, 에이전트 입력, 입력의 전달 결과를 PC 텍스트 파일로 남긴다.

**Architecture:** 코어 `Session`이 셸마다 하나인 기록 통로(`SessionRecorder`)에 네 가지 사건을 알린다. 앱의 `AgentLog`가 이를 복사해 용량이 제한된 대기줄에 넣고, 전용 스레드 하나가 텍스트로 바꿔 파일에 쓴다. 기록이 막히면 셸이 아니라 기록을 버린다.

**Tech Stack:** Rust(`baton-core`, `baton-ipc`, `rust/app/src-tauri`), TypeScript(`rust/app/src`), 새 크레이트 `vte =0.15.0`(제어 코드 해석)과 `unicode-width`(한글 폭).

**Spec:** `docs/superpowers/specs/2026-12-25-agent-session-log-design.md`

## Global Constraints

- 기본값은 끔. 저장 위치 `%LOCALAPPDATA%\Baton\logs`, 설정 `%LOCALAPPDATA%\Baton\settings.json`(`{"version":1,"agent_log":true}`).
- 보관 30일, 전체 500MB, 파일당 50MB, 대기줄 4MB(모든 셸 합계), 한 줄 64KB, 종료 대기 2초. MB는 1024×1024바이트다.
- 사용자 입력(`InputId::User`)과 사용자 제어 중의 출력은 어떤 경우에도 기록기에 전달하지 않는다.
- `SessionRecorder` 메서드는 레지스트리 잠금 안에서 불린다. 기다리기, 파일 접근, 앱 상태 잠금, 코어 재호출을 하지 않는다.
- 어댑터와 MCP/IPC 계약(v3)은 바꾸지 않는다. 에이전트가 기록을 읽는 도구를 만들지 않는다.
- 화면 문구는 설계 4.1의 문구를 그대로 쓴다.
- `rust/scripts/install-local.ps1`은 `--offline --locked`로 빌드한다. 새 크레이트는 `Cargo.lock`에 고정하고 한 번 내려받아 둔다.
- 커밋은 사용자가 요청할 때만 한다. `git add`는 파일을 명시한다.
- 모든 명령은 `rust/`에서 실행한다. 프런트엔드 명령만 `rust/app`에서 실행한다.

## Review Focus

1. 화면 폭보다 긴 명령: 셸이 줄을 접으며 보내는 `CR` 때문에 앞부분이 덮어써지면 안 된다 (Task 2).
2. 한글 명령을 지우고 고친 경우: 한글은 두 칸이므로 백스페이스 두 번에 한 글자가 지워져야 한다 (Task 2).
3. 에이전트 작업 중 SSH가 끊긴 경우: 기록이 이유와 함께 끝나고 전송 중이던 입력은 `전달 여부 모름(셸 종료)`이어야 한다 (Task 1, 4).
4. 기록 중인 파일을 메모장 등으로 열어 둔 경우: 기록이 계속돼야 한다 (Task 3).
5. 켜고 끄기를 빠르게 반복한 경우: 끈 동안의 내용이 남지 않고 다시 켠 뒤에는 정상 기록돼야 한다 (Task 4).

## 파일 구조

| 파일 | 역할 |
|---|---|
| `crates/baton-core/src/recorder.rs` (신규) | 기록 trait과 사건 타입 |
| `crates/baton-core/src/{session,input,registry,geometry}.rs` | 사건 알림 |
| `app/src-tauri/src/agent_log/text.rs` (신규) | 터미널 바이트 → 텍스트 줄 |
| `app/src-tauri/src/agent_log/format.rs` (신규) | 기록 줄 형식, 이름 정리 |
| `app/src-tauri/src/agent_log/store.rs` (신규) | 파일 생성, 보관 정리 |
| `app/src-tauri/src/agent_log/mod.rs` (신규) | 대기줄, 기록 스레드, 켜기·끄기 |
| `app/src-tauri/src/settings.rs` (신규) | 설정 파일 |
| `crates/baton-ipc/src/endpoint/windows.rs` | 권한 제한 폴더 함수 공개 |
| `app/src/agent-log.ts` (신규) | 체크 상자와 상태 표시 |

---

### Task 1: 코어가 에이전트 구간의 사건을 알린다

**Files:**
- Create: `crates/baton-core/src/recorder.rs`, `crates/baton-core/tests/recorder.rs`
- Modify: `crates/baton-core/src/lib.rs`, `session.rs`, `input.rs`, `registry.rs`, `geometry.rs`

**Interfaces (Produces):**

```rust
pub enum InputOutcome { Delivered, Uncertain, NotSent, UncertainClosed }
pub enum ControlEnd { Reclaimed, Closed(CloseReason) }
pub trait SessionRecorder: Send {
    fn started(&mut self, owner: ConnectionId);
    fn output(&mut self, owner: ConnectionId, columns: u16, bytes: &[u8]);
    fn input(&mut self, owner: ConnectionId, id: RequestId, payload: &[u8], outcome: InputOutcome);
    fn ended(&mut self, owner: ConnectionId, end: ControlEnd);
}
pub trait Recorder: Send + Sync { fn session(&self, id: SessionId) -> Box<dyn SessionRecorder>; }
impl Registry { pub fn set_recorder(&mut self, recorder: Arc<dyn Recorder>); }
```

`Registry::insert_session`이 기록기가 있을 때만 셸에 통로를 붙인다. `set_recorder`를 부르지 않으면 동작과 할당이 지금과 같다.

- [ ] **Step 1: 실패하는 테스트 작성** (`tests/recorder.rs`). 사건을 `Vec`에 모으는 가짜 기록기를 쓰고 `Session`을 직접 조작한다.
  - `user_output_and_user_input_are_never_recorded`: 사용자 제어 중 `receive`와 `submit_user`를 거친 뒤 사건 0개.
  - `agent_segment_records_output_with_the_same_boundary_as_public_output`: 전달 전 `b"before"`, 전달 후 `b"agent"`, `reclaim` 뒤 `b"after"`를 받으면 사건은 `started`, `output(120, "agent")`, `ended(Reclaimed)`뿐이다.
  - `each_input_outcome_is_recorded_once`: 전달됨 → `Delivered`, 전송 불확실 → `Uncertain`, 대기 중 `cancel_input` → `NotSent`. 같은 ID를 다시 제출하거나 취소해도 사건이 늘지 않는다.
  - `reclaim_during_a_write_records_the_result_before_the_end`: 쓰기 중 `reclaim`, 이어 `finish_write(Delivered)` → 순서가 `input(Delivered)`, `ended(Reclaimed)`.
  - `close_during_a_write_records_unknown_then_the_reason`: 하나는 전송 중, 하나는 대기 중일 때 `close(TransportLost)` → `input(UncertainClosed)`, `input(NotSent)`, `ended(Closed(TransportLost))`.
  - `last_chunk_before_output_overload_is_recorded`: 화면 대기줄을 `limits::UI_BYTES`까지 채운 뒤 `b"last"`를 받으면 오류가 나지만 `output("last")`가 있고 그 뒤에 `ended(Closed(OutputOverload))`가 온다.
  - `intervention_requests_are_not_recorded_as_input`.
- [ ] **Step 2: 실패 확인** — `cargo test -p baton-core --test recorder` → 컴파일 오류.
- [ ] **Step 3: `Inputs`에 결과 수집 추가** — `Inputs::take_settled(&mut self) -> Vec<(RequestId, Vec<u8>, InputOutcome)>`. `finish`, `cancel`, `invalidate_queued`, `clear`에서 `Pending`이 끝나는 순간에만 넣는다. `InputId::User`와 `intervention` 항목은 넣지 않는다. 기록기가 없으면 모으지 않는다.
- [ ] **Step 4: `Session`에서 알림**
  - 출력: `receive_scoped`에서 `queries.receive`보다 먼저, 상태가 `AgentOwned`이고 `scope.public_allowed`이며 epoch가 같을 때. `columns`는 `controls.last_sent.columns`.
  - 결과: `finish_write`, `cancel_input`, `begin_transition`, `close`에서 `take_settled`를 비운다. 항상 `ended`보다 먼저 알린다.
  - 시작과 끝: `finish_transition`의 `AgentOwned` 진입과 `Reclaiming → UserOwned`. `close`는 직전 상태가 `AgentOwned`나 `Reclaiming`일 때만 `ended`를 알린다.
- [ ] **Step 5: 통과 확인** — `cargo test -p baton-core` 전체 통과. 기존 테스트는 고치지 않는다.
- [ ] **Step 6: 커밋 (사용자 요청 시)** — `feat: 코어가 에이전트 제어 구간의 출력과 입력 결과를 알림`

### Task 2: 터미널 출력을 텍스트 줄로 바꾼다

**Files:**
- Create: `app/src-tauri/src/agent_log/mod.rs`(`mod text;`만), `app/src-tauri/src/agent_log/text.rs`(테스트 포함)
- Modify: `app/src-tauri/src/lib.rs`, `app/src-tauri/Cargo.toml`, `Cargo.lock`

**Interfaces (Produces):**

```rust
pub(crate) struct TextLines { /* vte::Parser와 현재 줄 */ }
impl TextLines {
    pub fn new() -> Self;
    pub fn push(&mut self, columns: u16, bytes: &[u8], out: &mut Vec<String>);
    pub fn finish(&mut self, out: &mut Vec<String>); // 끝나지 않은 줄을 내보낸다
}
```

현재 줄은 칸 배열로 둔다. 두 칸짜리 글자는 글자와 빈 자리 표시를 차지한다. 폭을 넘어 다음 행으로 접혀도 같은 줄이며, `CR`은 줄 처음이 아니라 **현재 행의 처음**으로 간다.

- [ ] **Step 1: 크레이트 추가** — `cargo add -p baton-app vte@=0.15.0 unicode-width`, 이어 `cargo fetch`. `cargo build -p baton-app --offline --locked`가 성공해야 한다.
- [ ] **Step 2: 실패하는 테스트 작성** (폭은 따로 적지 않으면 120)

| 테스트 | 입력 | 기대 |
|---|---|---|
| `strips_colour_and_title` | `\x1b]0;t\x07\x1b[31mred\x1b[0m\r\n` | `["red"]` |
| `keeps_only_the_last_progress_state` | `10%\r50%\r100%\r\n` | `["100%"]` |
| `erase_to_end_of_line` | `abcdef\r\x1b[Kxy\r\n` | `["xy"]` |
| `wrapped_command_keeps_its_beginning` | 폭 20, `"a"×20 + " \r" + "b"×5 + "\r\n"` | `["a"×20 + "b"×5]` |
| `backspace_removes_a_wide_character` | `가나\b\b\x1b[K다\r\n` | `["가다"]` |
| `insert_and_delete_in_the_middle` | `abc\x1b[2D\x1b[1PX\r\n` | `["aX"]` |
| `clear_keeps_earlier_lines` | `one\r\n\x1b[H\x1b[2J\x1b[3Jtwo\r\n` | `["one","two"]` |
| `erase_below_does_not_split_the_prompt` | `$ \x1b[Jls\r\n` | `["$ ls"]` |
| `full_screen_is_marked` | `\x1b[?1049hvim\x1b[?1049l$ \r\n` | `["[전체 화면 시작]","vim","[전체 화면 끝]","$ "]` |
| `split_input_gives_the_same_text` | 위 입력 전부를 한 바이트씩 | 한 번에 넣은 결과와 같다 |
| `invalid_utf8_becomes_replacement` | `a\xffb\r\n` | `["a\u{fffd}b"]` |
| `very_long_line_is_split_at_64_kib` | `"x"×70000` + `finish` | 길이 65536과 4464인 두 줄 |

- [ ] **Step 3: 실패 확인** — `cargo test -p baton-app agent_log::text` → 컴파일 오류.
- [ ] **Step 4: 구현** — `vte::Perform`으로 처리한다. 줄 안에서 처리하는 코드: `CR`, `BS`, `TAB`(8칸), CSI `C D G K P @`, 접힌 행 안의 `A B`, 매개변수 0인 `J`. 줄바꿈으로 처리하는 코드: `LF`, CSI `H f E F d`, 0이 아닌 `J`, 접힌 행을 벗어나는 `A B`. 빈 줄 상태의 줄바꿈 처리는 `LF`일 때만 빈 줄을 만든다. 전체 화면은 `?1049`, `?1047`, `?47`. 나머지는 버린다.
- [ ] **Step 5: 통과 확인** — 같은 명령, 전부 통과.
- [ ] **Step 6: 커밋 (사용자 요청 시)** — `feat: 터미널 출력을 기록용 텍스트로 변환`

### Task 3: 기록 형식과 파일 보관

**Files:**
- Create: `app/src-tauri/src/agent_log/format.rs`, `app/src-tauri/src/agent_log/store.rs`(각각 테스트 포함)
- Modify: `crates/baton-ipc/src/endpoint/windows.rs`, `crates/baton-ipc/src/endpoint.rs`, `app/src-tauri/Cargo.toml`(Windows용 `windows-sys =0.61.2`, 현지 시각)

**Interfaces (Produces):**

```rust
// baton-ipc: 없으면 만들고, 있으면 소유자와 권한을 검사한다. 부모 폴더의 권한은 바꾸지 않는다.
pub fn prepare_private_dir(path: &Path) -> Result<(), WireError>;

// format.rs
pub(crate) struct LocalTime { pub year: u16, pub month: u8, pub day: u8, pub hour: u8, pub minute: u8, pub second: u8, pub offset_minutes: i32 }
pub(crate) struct ShellMeta { pub label: String, pub host: String, pub port: u16, pub username: String }
pub(crate) fn file_name(t: &LocalTime, meta: &ShellMeta, id: SessionId, part: u32) -> String;
pub(crate) fn is_log_name(name: &str) -> bool;
pub(crate) fn header(t: &LocalTime, meta: &ShellMeta, id: SessionId) -> String;
pub(crate) fn started(t: &LocalTime, name: Option<&str>, owner: ConnectionId) -> String;
pub(crate) fn input(t: &LocalTime, id: RequestId, payload: &[u8], outcome: InputOutcome) -> String;
pub(crate) fn ended(t: &LocalTime, end: ControlEnd) -> String;

// store.rs
pub(crate) trait LogStore: Send {
    fn create(&mut self, name: &str) -> io::Result<Box<dyn Write + Send>>;
    fn prune(&mut self, active: &BTreeSet<String>);
}
pub(crate) struct DirStore { /* 폴더, 한도 */ }
impl DirStore { pub fn new(dir: PathBuf) -> Self; }
```

- [ ] **Step 1: 실패하는 테스트 작성 (`format.rs`)**
  - 설계 4.3 예시의 머리글, 시작, 입력 두 줄, 끝 줄이 글자까지 같다. 끝 이유 문구: `Reclaimed` 사용자가 회수, `User` 사용자가 연결 종료, `RemoteClosed` 서버가 종료, `TransportLost`·`ConnectionLost` 연결 끊김, `AppExit` Baton 종료, `TransitionTimeout` 제어권 전환 시간 초과, `OutputOverload` 출력이 너무 많음, `FrontendLost` 화면 연결 끊김, `CounterExhausted` 내부 한도 초과.
  - 결과 문구 네 가지: `전달됨`, `전달 여부 모름`, `보내지 않음`, `전달 여부 모름(셸 종료)`.
  - `payload_controls_are_visible`: `b"a\nb\x03\x1b\r"` → `a<LF>b<Ctrl+C><0x1b><Enter>`.
  - `names_cannot_forge_records`: 이름 `"x\n=== 가짜"` → 결과에 줄바꿈이 없다.
  - `file_name_is_safe`: 이름 `..\\a/b:서버 1` → `..`, `\`, `/`, `:`, 공백이 없고 `서버`는 남는다. 이름이 비면 `host`를 쓰고, 정리 뒤에도 비면 `shell`. 32자로 자른다. `is_log_name(file_name(..))`은 참, `notes.log`와 `2026-12-25.log`는 거짓. `part`가 1이면 접미사 없음, 2면 `_2`.
- [ ] **Step 2: 실패하는 테스트 작성 (`store.rs`)** — 임시 폴더와 파일 수정 시각 지정을 쓴다.
  - `prune_removes_expired_then_oldest_until_under_limit`: 31일 된 파일은 지우고, 남은 합계가 500MB 이하가 될 때까지 오래된 것부터 지운다. 시험에서는 한도를 생성자 인자로 줄인다.
  - `prune_keeps_active_and_foreign_files`: 쓰는 중인 이름, `notes.log`, 하위 폴더는 남는다.
  - `prune_does_not_create_the_directory`.
  - `create_never_overwrites`: 같은 이름이 있으면 오류.
  - `writing_continues_while_another_reader_has_the_file_open`.
  - Windows: `prepared_directory_is_private_and_links_are_rejected` — 만든 폴더를 다시 검사하면 통과, 모두에게 열린 기존 폴더와 junction 경로는 오류.
- [ ] **Step 3: 실패 확인** — `cargo test -p baton-app agent_log`, `cargo test -p baton-ipc private_dir` → 컴파일 오류.
- [ ] **Step 4: 구현** — `prepare_private_dir`는 기존 `Security::current()`와 `Security::directory`를 부른다. `DirStore::create`는 부모 `Baton` 폴더가 없으면 일반 폴더로 만들고, `logs`는 `prepare_private_dir`로 만든 뒤 `create_new`로 연다. Windows가 아니면 `create`는 `Unsupported` 오류다.
- [ ] **Step 5: 통과 확인** — 위 두 명령과 `cargo test -p baton-ipc` 전체 통과.
- [ ] **Step 6: 커밋 (사용자 요청 시)** — `feat: 에이전트 작업 기록의 형식과 보관 규칙 추가`

### Task 4: 대기줄과 기록 스레드

**Files:**
- Modify: `app/src-tauri/src/agent_log/mod.rs`
- Create: `app/src-tauri/src/agent_log/tests.rs`

**Interfaces:**
- Consumes: Task 1의 trait, Task 2의 `TextLines`, Task 3의 `format`, `LogStore`.
- Produces:

```rust
pub struct LogStatus { pub enabled: bool, pub failed: Vec<Id> } // Clone, Debug, Default, PartialEq, Serialize
pub(crate) trait LogHost: Send + Sync {
    fn owner_name(&self, owner: ConnectionId) -> Option<String>;
    fn log_status(&self, status: LogStatus);
}
pub struct AgentLog; // Arc로 공유, Recorder 구현
impl AgentLog {
    pub(crate) fn start(store: Box<dyn LogStore>, clock: Box<dyn Fn() -> LocalTime + Send>, enabled: bool) -> Arc<Self>;
    pub(crate) fn set_host(&self, host: Weak<dyn LogHost>);
    pub(crate) fn register(&self, id: SessionId, meta: ShellMeta);
    pub(crate) fn forget(&self, id: SessionId);
    pub(crate) fn set_enabled(&self, enabled: bool);
    pub(crate) fn status(&self) -> LogStatus;
    pub(crate) fn finish(&self, wait: Duration) -> bool; // 시간 안에 다 썼으면 true. 블로킹 호출
}
```

동작 규칙
- 채널은 하나다. 출력과 입력은 바이트 수를 원자적 카운터에 더해 4MB를 넘으면 버리고, 셸 통로의 `gap` 표시를 켠다. 시작, 끝, 등록, 켜기·끄기, 종료는 용량과 무관하게 넣는다.
- `gap`이 켜진 통로는 다음에 넣는 데 성공한 사건이나 `ended` 앞에 누락 사건을 먼저 넣는다.
- 꺼져 있으면 통로는 플래그만 읽고 돌아간다. 켜짐 여부는 넣을 때 판단하고, 끄기는 채널에도 넣어 열린 구간을 `=== … 기록 끔`으로 끝낸다.
- 시작 사건 없이 내용이 오면(제어 도중에 켠 경우) `=== … 에이전트 제어 중 · 기록 시작 · Claude 세션 …`을 먼저 쓴다.
- 입력 줄은 끝나지 않은 출력 줄을 끊지 않고 먼저 쓴다. 구간이 끝나거나 꺼질 때 남은 출력 줄을 쓴다.
- 50MB 초과는 다음 줄을 쓰기 전에 검사하고 다음 번호 파일로 넘어간다. 새 파일에도 머리글을 쓴다.
- 쓰기 오류가 나면 그 셸은 `failed`에 넣고 구간 끝까지 버린다. 다음 시작 때 새 파일로 다시 시도하고, 성공하면 `failed`에서 뺀다.
- 채널이 빌 때마다 `flush`한다. 상태가 바뀔 때만 `log_status`를 부르며, 이때 내부 잠금을 잡고 있지 않는다.

- [ ] **Step 1: 실패하는 테스트 작성** — 메모리 저장소와 고정 시계를 쓴다.
  - `one_shell_reuses_one_file_across_handoffs`: 두 번 전달하면 파일 1개, 시작·끝 줄이 두 쌍.
  - `two_shells_never_mix`.
  - `disabled_log_creates_nothing`.
  - `stalled_disk_never_blocks_the_caller_and_leaves_a_gap_mark`: 쓰기를 막은 저장소에서 64KB 출력을 100번 넣어도 1초 안에 돌아온다. 풀면 파일에 `[기록 누락] 저장이 밀려 일부 내용이 빠졌습니다`가 있다.
  - `write_failure_is_reported_and_next_handoff_retries_in_a_new_file`.
  - `lost_connection_ends_the_segment_with_its_reason`: 전송 중 입력이 `전달 여부 모름(셸 종료)`, 이어 `연결 끊김`.
  - `rapid_toggling_records_only_enabled_periods`: 켬 → `A` → 끔 → `B` → 켬 → `C`이면 `A`, `C`만 있고 `B`는 없다.
  - `remote_output_cannot_forge_records`: 출력 `=== 가짜\r\n[입력]\r\n` → 두 줄 모두 `| `로 시작한다.
  - `large_file_rolls_over`: 한도를 줄여 `_2` 파일이 생기고 두 파일 모두 머리글이 있다.
  - `finish_returns_false_when_the_disk_is_stuck`: 100ms를 주면 1초 안에 `false`.
- [ ] **Step 2: 실패 확인** — `cargo test -p baton-app agent_log::tests` → 컴파일 오류.
- [ ] **Step 3: 구현**
- [ ] **Step 4: 통과 확인** — 같은 명령을 10번 반복해 모두 통과(시간 의존 실패 확인).
- [ ] **Step 5: 커밋 (사용자 요청 시)** — `feat: 셸을 막지 않는 기록 스레드 추가`

### Task 5: 앱에 연결한다

**Files:**
- Create: `app/src-tauri/src/settings.rs`, `app/src-tauri/src/agent_log_app_tests.rs`
- Modify: `app/src-tauri/src/{app,lifecycle,dto,commands,main,lib}.rs`, `app/src-tauri/tests/service.rs`

**Interfaces (Produces):**

```rust
impl AppService {
    pub fn with_agent_log(connector: Arc<dyn Connector>, sink: Arc<dyn EventSink>, base: PathBuf) -> Arc<Self>; // base = %LOCALAPPDATA%\Baton
    pub fn set_agent_log(&self, enabled: bool) -> Result<(), AppError>;
    pub fn log_dir(&self) -> Result<PathBuf, AppError>; // 권한 검사까지 마친 폴더
}
// settings.rs
pub(crate) fn load(base: &Path) -> bool;
pub(crate) fn save(base: &Path, agent_log: bool) -> io::Result<()>;
// dto.rs: UiEvent::AgentLog { enabled: bool, failed: Vec<Id> }  → {"type":"agent_log",…}
// commands.rs: set_agent_log(request: { enabled: bool }), open_log_folder()
```

기존 `with_connector`는 기록기 없이 그대로 둔다. 기존 테스트가 실제 사용자 폴더를 건드리지 않게 하기 위해서다.

- [ ] **Step 1: 실패하는 테스트 작성**
  - `settings.rs`: 저장 후 읽으면 같은 값. 파일 없음, 깨진 JSON, `version` 2는 모두 끔. 저장 뒤 임시 파일이 남지 않는다.
  - `agent_log_app_tests.rs`(`#[cfg(all(test, windows))]`, `agent_bridge_tests`의 연결 fixture 방식): `only_the_agent_segment_reaches_the_file` — 켬 → 출력 `USER-1` → 전달 → 에이전트 입력 `ls` → 출력 `AGENT` → 회수 → 사용자 입력 `USER-SECRET` → 출력 `USER-2` → `shutdown`. 파일에 `ls`와 `AGENT`는 있고 `USER-`는 없다.
  - `failed_setting_save_keeps_the_previous_state`: 저장할 수 없는 `base`면 오류를 돌려주고 켜짐 상태가 바뀌지 않는다.
  - `shutdown_is_bounded_when_logging_is_stuck`.
  - `tests/service.rs` 허용 목록 끝에 `"set_agent_log"`, `"open_log_folder"`를 이 순서로 추가한다.
- [ ] **Step 2: 실패 확인** — `cargo test -p baton-app` → 컴파일 오류.
- [ ] **Step 3: 구현**
  - `with_agent_log`: `settings::load` → `AgentLog::start` → `Registry::set_recorder` → 서비스 생성 → `set_host`. 시작 때 `prune`을 한 번 부른다(기능이 꺼져 있어도).
  - `connect`에서 셸 예약 전에 `register`, `remove`에서 `forget`. `LogHost`는 `AppService`가 구현하고 이름은 `connection_names`에서 찾는다.
  - `set_agent_log`는 설정 저장에 성공한 뒤에만 상태를 바꾼다. `start_frontend`가 현재 상태를 한 번 보낸다.
  - `shutdown`은 기존 `join!`이 끝난 뒤 `spawn_blocking`으로 `finish(2초)`를 기다린다.
  - `open_log_folder`는 `log_dir()`이 준 경로만 `explorer.exe`에 인자로 넘긴다. 폴더가 없으면 만들어 연다. 두 명령 모두 기존 `local(&window)` 검사를 먼저 한다.
  - `main.rs`는 이미 읽는 `LOCALAPPDATA`에 `Baton`을 붙여 `with_agent_log`를 부른다.
- [ ] **Step 4: 통과 확인** — `cargo test --workspace` 전체 통과, `cargo build -p baton-app --features desktop` 경고 없음.
- [ ] **Step 5: 커밋 (사용자 요청 시)** — `feat: 에이전트 작업 기록 설정과 종료 처리 연결`

### Task 6: 화면

**Files:**
- Create: `app/src/agent-log.ts`, `app/tests/agent-log.test.mjs`
- Modify: `app/src/main.ts`, `app/src/bridge.ts`, `app/src/style.css`

**Interfaces (Produces):**

```ts
export type LogStatus={enabled:boolean;failed:string[]};
export function logNotice(status:LogStatus,session:{id:string;state:string}|undefined):''|'기록 중'|'기록을 저장하지 못했습니다';
export class AgentLogView{constructor(root:HTMLElement,send:(name:string,request:unknown)=>Promise<unknown>,error:(e:unknown)=>void);update(status:LogStatus):void}
```

`bridge.ts`의 `Event`에 `{type:'agent_log';enabled:boolean;failed:string[]}`를 추가한다.

- [ ] **Step 1: 실패하는 테스트 작성** — `logNotice`: 꺼짐 → `''`; 켜짐과 `agent_owned` → `기록 중`; 켜짐과 `user_owned` → `''`; `failed`에 있으면 상태와 무관하게 실패 문구; 셸이 없으면 `''`.
- [ ] **Step 2: 실패 확인** — `npm test` → 모듈 없음.
- [ ] **Step 3: 구현** — 왼쪽 목록과 연결 양식 사이에 체크 상자 `에이전트 작업 기록 저장`, 문구 `화면에 나온 비밀 값도 파일에 남습니다.`, 버튼 `기록 폴더 열기`를 둔다. 체크 상자는 앱이 보낸 상태만 따른다. 요청 중에는 비활성화하고, 실패하면 이전 값으로 돌아간다. `logNotice` 문구는 제목 아래 별도 요소에 둔다.
- [ ] **Step 4: 통과 확인** — `npm test`, `npm run build` 통과.
- [ ] **Step 5: 커밋 (사용자 요청 시)** — `feat: 에이전트 작업 기록 켜기와 상태 표시`

### Task 7: 실제 앱 확인과 문서

**Files:**
- Modify: `docs/rust-personal-use.md`

- [ ] **Step 1: release 빌드** — 설치 스크립트와 같은 옵션(`desktop,tauri/custom-protocol`, `--offline --locked`)으로 빌드한다. 설치된 Baton은 바꾸지 않는다.
- [ ] **Step 2: 격리 실행** — 별도 `LOCALAPPDATA`와 WebView2 폴더, 로컬 시험용 SSH 서버로 켜기 → 전달 → 명령 → 회수 → 사용자 입력 → 앱 종료 → 재실행. 파일에 에이전트 구간만 있고 설정이 유지되며 `기록 폴더 열기`가 격리 폴더를 연다.
- [ ] **Step 3: 실제 bash 출력 확인** — 사용할 수 있는 실제 bash에서 화면 폭보다 긴 명령, 한글 수정, `clear`, tmux를 실행해 파일을 읽어 본다. Task 2의 접힘 규칙은 bash 동작에 대한 지식으로 정한 것이라 여기서 처음 실물로 확인한다.
- [ ] **Step 4: 부하 비교** — 기록을 켰을 때와 껐을 때 같은 대량 출력(20MB)이 화면에 도착하는 시간을 각각 5회 재고 중앙값을 비교한다. 10% 넘게 느리면 완료로 보지 않고 원인을 찾는다.
- [ ] **Step 5: 문서** — 켜는 방법, 파일 위치, 보관 기간, 설계 6장의 한계를 적는다.
- [ ] **Step 6: 전체 확인** — `cargo test --workspace`, `npm test`, `npm run build`. 시험용 폴더와 프로세스를 정리한다.
- [ ] **Step 7: 커밋 (사용자 요청 시)** — `docs: 에이전트 작업 기록 사용법 추가`
