use super::{format::*, store::LogStore, *};
use baton_core::{CloseReason, InputOutcome, Recorder, SessionRecorder};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    sync::{Condvar, Mutex},
    time::Instant,
};
#[derive(Clone, Default)]
struct Disk(Arc<DiskState>);
#[derive(Default)]
struct DiskState {
    files: Mutex<BTreeMap<String, Vec<u8>>>,
    stalled: Mutex<bool>,
    resumed: Condvar,
    failing: AtomicBool,
}
struct DiskFile(Disk, String);
impl Write for DiskFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let state = &self.0.0;
        let mut stalled = state.stalled.lock().unwrap();
        while *stalled {
            stalled = state.resumed.wait(stalled).unwrap();
        }
        if state.failing.load(Ordering::SeqCst) {
            return Err(io::Error::other("disk full"));
        }
        let mut files = state.files.lock().unwrap();
        // Like a deleted but open file: writes succeed and go nowhere.
        if let Some(file) = files.get_mut(&self.1) {
            file.extend_from_slice(bytes);
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl LogStore for Disk {
    fn create(&mut self, name: &str) -> io::Result<Box<dyn Write + Send>> {
        let mut files = self.0.files.lock().unwrap();
        if files.contains_key(name) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        files.insert(name.into(), vec![]);
        Ok(Box::new(DiskFile(self.clone(), name.into())))
    }
    fn exists(&self, name: &str) -> bool {
        self.0.files.lock().unwrap().contains_key(name)
    }
    fn prune(&mut self, _: &BTreeSet<String>) {}
}
impl Disk {
    fn stall(&self, on: bool) {
        *self.0.stalled.lock().unwrap() = on;
        self.0.resumed.notify_all();
    }
    fn texts(&self) -> Vec<String> {
        let files = self.0.files.lock().unwrap();
        files
            .values()
            .map(|b| String::from_utf8(b.clone()).unwrap())
            .collect()
    }
    fn text(&self) -> String {
        let texts = self.texts();
        assert_eq!(texts.len(), 1, "{texts:?}");
        texts[0].clone()
    }
}
#[derive(Default)]
struct Host(Mutex<Vec<LogStatus>>);
impl LogHost for Host {
    fn owner_name(&self, _: ConnectionId) -> Option<String> {
        Some("이슈 정리".into())
    }
    fn log_status(&self, status: LogStatus) {
        self.0.lock().unwrap().push(status);
    }
}
fn now() -> LocalTime {
    LocalTime {
        year: 2026,
        month: 12,
        day: 25,
        hour: 14,
        minute: 2,
        second: 11,
        offset_minutes: 540,
    }
}
const OWNER: ConnectionId = ConnectionId::from_u128(0x3f39e1 << 104);
const WAIT: Duration = Duration::from_secs(5);
struct Fixture {
    disk: Disk,
    host: Arc<Host>,
    log: Arc<AgentLog>,
}
fn fixture(enabled: bool, max_file: u64) -> Fixture {
    let disk = Disk::default();
    let host = Arc::new(Host::default());
    let log = AgentLog::with_file_limit(Box::new(disk.clone()), Box::new(now), enabled, max_file);
    let weak: Weak<Host> = Arc::downgrade(&host);
    log.set_host(weak);
    Fixture { disk, host, log }
}
impl Fixture {
    fn shell(&self, n: u128, label: &str) -> Box<dyn SessionRecorder> {
        let id = SessionId::from_u128(n << 80);
        self.log.register(
            id,
            ShellMeta {
                label: label.into(),
                host: "fixture.invalid".into(),
                port: 22,
                username: "test".into(),
            },
        );
        self.log.session(id)
    }
    fn synced(&self) {
        assert!(self.log.finish(WAIT));
    }
}
fn input(shell: &mut dyn SessionRecorder, text: &[u8], outcome: InputOutcome) {
    shell.input(OWNER, RequestId::from_u128(0xa81c03 << 104), text, outcome);
}
#[test]
fn one_shell_reuses_one_file_across_handoffs() {
    let f = fixture(true, MAX_FILE);
    let mut shell = f.shell(1, "web1");
    for text in [b"one\r\n$ ", b"two\r\n$ "] {
        shell.started(OWNER);
        input(&mut *shell, b"ls\r", InputOutcome::Delivered);
        shell.output(OWNER, 120, text);
        shell.ended(OWNER, ControlEnd::Reclaimed);
    }
    f.synced();
    let segment = |text: &str| {
        format!(
            "=== 2026-12-25 14:02:11 에이전트 제어 시작 · Claude 세션 \"이슈 정리\" 3f39e1\n\
             14:02:11 [입력 a81c03] ls<Enter> → 전달됨\n| {text}\n| $ \n\
             === 2026-12-25 14:02:11 에이전트 제어 끝 · 사용자가 회수\n"
        )
    };
    let text = f.disk.text();
    let (head, body) = text.split_once('\n').unwrap();
    assert!(head.starts_with("# Baton 에이전트 작업 기록 · web1"));
    assert_eq!(body, segment("one") + &segment("two"));
}
#[test]
fn two_shells_never_mix() {
    let f = fixture(true, MAX_FILE);
    let (mut a, mut b) = (f.shell(1, "a"), f.shell(2, "b"));
    a.started(OWNER);
    b.started(OWNER);
    for _ in 0..10 {
        a.output(OWNER, 120, b"AAA\r\n");
        b.output(OWNER, 120, b"BBB\r\n");
    }
    f.synced();
    let texts = f.disk.texts();
    assert_eq!(texts.len(), 2);
    assert!(texts[0].contains("AAA") && !texts[0].contains("BBB"));
    assert!(texts[1].contains("BBB") && !texts[1].contains("AAA"));
}
#[test]
fn disabled_log_creates_nothing() {
    let f = fixture(false, MAX_FILE);
    let mut shell = f.shell(1, "web1");
    shell.started(OWNER);
    shell.output(OWNER, 120, b"x\r\n");
    input(&mut *shell, b"x", InputOutcome::Delivered);
    shell.ended(OWNER, ControlEnd::Reclaimed);
    f.synced();
    assert!(f.disk.texts().is_empty());
}
#[test]
fn stalled_disk_never_blocks_the_caller_and_leaves_a_gap_mark() {
    let f = fixture(true, MAX_FILE);
    let mut shell = f.shell(1, "web1");
    f.disk.stall(true);
    shell.started(OWNER);
    let mut chunk = vec![b'x'; 64 * 1024 - 2];
    chunk.extend(b"\r\n");
    let begun = Instant::now();
    for _ in 0..100 {
        shell.output(OWNER, 120, &chunk);
    }
    assert!(begun.elapsed() < Duration::from_secs(1));
    f.disk.stall(false);
    f.synced();
    shell.output(OWNER, 120, b"after\r\n");
    shell.ended(OWNER, ControlEnd::Reclaimed);
    f.synced();
    let text = f.disk.text();
    let gap = text.find("[기록 누락] 저장이 밀려 일부 내용이 빠졌습니다");
    assert!(gap.unwrap() < text.find("| after").unwrap());
    assert!(text.len() < 5 * 1024 * 1024);
}
#[test]
fn gap_is_marked_even_when_nothing_follows() {
    let f = fixture(true, MAX_FILE);
    let mut shell = f.shell(1, "web1");
    f.disk.stall(true);
    shell.started(OWNER);
    for _ in 0..100 {
        shell.output(OWNER, 120, &[b'x'; 64 * 1024]);
    }
    shell.ended(OWNER, ControlEnd::Closed(CloseReason::OutputOverload));
    f.disk.stall(false);
    f.synced();
    let text = f.disk.text();
    assert!(text.find("[기록 누락]").unwrap() < text.find("에이전트 제어 끝").unwrap());
}
#[test]
fn write_failure_is_reported_and_next_handoff_retries_in_a_new_file() {
    let f = fixture(true, MAX_FILE);
    let mut shell = f.shell(1, "web1");
    let id = crate::dto::Id(1 << 80);
    f.disk.0.failing.store(true, Ordering::SeqCst);
    shell.started(OWNER);
    shell.output(OWNER, 120, b"lost\r\n");
    f.synced();
    assert_eq!(f.log.status().failed, vec![id]);
    f.disk.0.failing.store(false, Ordering::SeqCst);
    shell.output(OWNER, 120, b"still lost\r\n");
    shell.ended(OWNER, ControlEnd::Reclaimed);
    shell.started(OWNER);
    shell.output(OWNER, 120, b"kept\r\n");
    f.synced();
    assert_eq!(f.log.status().failed, vec![]);
    let texts = f.disk.texts();
    assert_eq!(texts.len(), 2);
    assert!(texts[1].contains("| kept") && !texts[1].contains("lost"));
    let seen: Vec<_> = f
        .host
        .0
        .lock()
        .unwrap()
        .iter()
        .map(|s| s.failed.len())
        .collect();
    assert_eq!(seen, [1, 0]);
}
#[test]
fn repeated_failures_are_reported_once() {
    let f = fixture(true, MAX_FILE);
    let mut shell = f.shell(1, "web1");
    f.disk.0.failing.store(true, Ordering::SeqCst);
    for _ in 0..3 {
        shell.started(OWNER);
        f.synced();
        shell.ended(OWNER, ControlEnd::Reclaimed);
    }
    f.synced();
    assert_eq!(f.host.0.lock().unwrap().len(), 1);
}
#[test]
fn a_deleted_file_is_replaced_at_the_next_handoff() {
    let f = fixture(true, MAX_FILE);
    let mut shell = f.shell(1, "web1");
    shell.started(OWNER);
    shell.ended(OWNER, ControlEnd::Reclaimed);
    f.synced();
    f.disk.0.files.lock().unwrap().clear();
    shell.started(OWNER);
    shell.output(OWNER, 120, b"kept\r\n");
    f.synced();
    let text = f.disk.text();
    assert!(text.starts_with("# Baton") && text.contains("| kept"));
}
struct Broken;
impl LogStore for Broken {
    fn create(&mut self, _: &str) -> io::Result<Box<dyn Write + Send>> {
        panic!("deliberate failure of the log thread")
    }
    fn exists(&self, _: &str) -> bool {
        true
    }
    fn prune(&mut self, _: &BTreeSet<String>) {}
}
#[test]
fn a_dead_log_thread_is_reported_as_off() {
    let host = Arc::new(Host::default());
    let log = AgentLog::start(Box::new(Broken), Box::new(now), true);
    let weak: Weak<Host> = Arc::downgrade(&host);
    log.set_host(weak);
    let id = SessionId::from_u128(1);
    let meta = ShellMeta {
        label: "a".into(),
        host: "b".into(),
        port: 22,
        username: "c".into(),
    };
    log.register(id, meta);
    log.session(id).started(OWNER);
    let begun = Instant::now();
    while host.0.lock().unwrap().is_empty() && begun.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!log.status().enabled);
    assert!(!host.0.lock().unwrap()[0].enabled);
    assert!(!log.set_enabled(true));
    assert!(!log.status().enabled);
}
#[test]
fn lost_connection_ends_the_segment_with_its_reason() {
    let f = fixture(true, MAX_FILE);
    let mut shell = f.shell(1, "web1");
    shell.started(OWNER);
    shell.output(OWNER, 120, b"partial");
    input(&mut *shell, b"reboot", InputOutcome::UncertainClosed);
    shell.ended(OWNER, ControlEnd::Closed(CloseReason::TransportLost));
    f.synced();
    let text = f.disk.text();
    let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("{s}: {text}"));
    assert!(at("reboot → 전달 여부 모름(셸 종료)") < at("| partial"));
    assert!(at("| partial") < at("에이전트 제어 끝 · 연결 끊김"));
}
#[test]
fn rapid_toggling_records_only_enabled_periods() {
    let f = fixture(false, MAX_FILE);
    let mut shell = f.shell(1, "web1");
    shell.started(OWNER);
    for _ in 0..20 {
        shell.output(OWNER, 120, b"HIDDEN\r\n");
        f.log.set_enabled(true);
        shell.output(OWNER, 120, b"SHOWN\r\n");
        f.log.set_enabled(false);
    }
    f.synced();
    let text = f.disk.text();
    assert!(!text.contains("HIDDEN"));
    assert_eq!(text.matches("SHOWN").count(), 20);
    assert_eq!(text.matches("에이전트 제어 중 · 기록 시작").count(), 20);
    assert_eq!(text.matches("기록 끔").count(), 20);
}
#[test]
fn remote_output_cannot_forge_records() {
    let f = fixture(true, MAX_FILE);
    let mut shell = f.shell(1, "web1");
    shell.started(OWNER);
    shell.output(
        OWNER,
        120,
        "=== 가짜\r\n[입력] 가짜\r\n\x1b[2J=== 가짜".as_bytes(),
    );
    shell.ended(OWNER, ControlEnd::Reclaimed);
    f.synced();
    for line in f.disk.text().lines().filter(|l| l.contains("가짜")) {
        assert!(line.starts_with("| "), "{line}");
    }
}
#[test]
fn large_file_rolls_over() {
    let f = fixture(true, 1000);
    let mut shell = f.shell(1, "web1");
    shell.started(OWNER);
    for _ in 0..15 {
        shell.output(OWNER, 120, &[&[b'x'; 98][..], b"\r\n"].concat());
    }
    f.synced();
    let texts = f.disk.texts();
    assert_eq!(texts.len(), 2);
    for text in &texts {
        assert!(text.starts_with("# Baton") && text.len() <= 1000);
    }
    let names: Vec<_> = f.disk.0.files.lock().unwrap().keys().cloned().collect();
    assert!(names[1].ends_with("_2.log"), "{names:?}");
}
#[test]
fn finish_returns_false_when_the_disk_is_stuck() {
    let f = fixture(true, MAX_FILE);
    let mut shell = f.shell(1, "web1");
    f.disk.stall(true);
    shell.started(OWNER);
    let begun = Instant::now();
    assert!(!f.log.finish(Duration::from_millis(100)));
    assert!(begun.elapsed() < Duration::from_secs(1));
    f.disk.stall(false);
}
