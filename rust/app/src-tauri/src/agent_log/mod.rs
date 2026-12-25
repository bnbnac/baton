//! Keeps what agents did in handed-off shells as text files. Callers only copy
//! into a bounded queue; one thread does all formatting and disk work.
mod format;
mod store;
#[cfg(test)]
mod tests;
mod text;
use crate::dto::Id;
use baton_core::{
    ConnectionId, ControlEnd, InputOutcome, Recorder, RequestId, SessionId, SessionRecorder,
};
pub(crate) use format::{LocalTime, ShellMeta};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, BufWriter, Write},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    time::Duration,
};
pub(crate) use store::{DirStore, LogStore, prepare};
use text::TextLines;

/// Copied but unwritten content across all shells.
const MAX_QUEUED: usize = 4 * 1024 * 1024;
/// Charged per queued item so that tiny ones cannot grow the queue without bound.
const ITEM_COST: usize = 128;
const MAX_FILE: u64 = 50 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogStatus {
    pub enabled: bool,
    /// Shells whose current records could not be written.
    pub failed: Vec<Id>,
}
/// Called from the log thread or from `set_enabled`, never under a core lock.
pub(crate) trait LogHost: Send + Sync {
    fn owner_name(&self, owner: ConnectionId) -> Option<String>;
    fn log_status(&self, status: LogStatus);
}
/// Status must stay readable after a panic of the log thread.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
type Clock = Box<dyn Fn() -> LocalTime + Send>;
enum Item {
    Register(SessionId, ShellMeta),
    Forget(SessionId),
    Enabled(bool),
    Started(SessionId, ConnectionId),
    Gap(SessionId, ConnectionId),
    Output(SessionId, ConnectionId, u16, Vec<u8>),
    Input(SessionId, ConnectionId, RequestId, Vec<u8>, InputOutcome),
    Ended(SessionId, ControlEnd),
    Finish(Sender<()>),
}
#[derive(Default)]
struct Shared {
    enabled: AtomicBool,
    queued: AtomicUsize,
    failed: Mutex<BTreeSet<SessionId>>,
    // Keeps notifications in the order of the states they describe.
    notifying: Mutex<()>,
    host: OnceLock<Weak<dyn LogHost>>,
}
impl Shared {
    fn status(&self) -> LogStatus {
        LogStatus {
            enabled: self.enabled.load(Ordering::Acquire),
            failed: lock(&self.failed)
                .iter()
                .map(|id| Id(id.as_u128()))
                .collect(),
        }
    }
    fn host(&self) -> Option<Arc<dyn LogHost>> {
        self.host.get()?.upgrade()
    }
    fn notify(&self) {
        let _order = lock(&self.notifying);
        if let Some(host) = self.host() {
            host.log_status(self.status());
        }
    }
}
pub struct AgentLog {
    shared: Arc<Shared>,
    items: Sender<Item>,
    toggle: Mutex<()>,
}
impl AgentLog {
    pub(crate) fn start(store: Box<dyn LogStore>, clock: Clock, enabled: bool) -> Arc<Self> {
        Self::with_file_limit(store, clock, enabled, MAX_FILE)
    }
    fn with_file_limit(
        store: Box<dyn LogStore>,
        clock: Clock,
        enabled: bool,
        max_file: u64,
    ) -> Arc<Self> {
        let shared = Arc::new(Shared::default());
        shared.enabled.store(enabled, Ordering::Release);
        let (items, queue) = mpsc::channel();
        let writer = Writer {
            shared: shared.clone(),
            store,
            clock,
            max_file,
            enabled,
            shells: BTreeMap::new(),
        };
        // Without the thread nothing is recorded; shells must keep working.
        if std::thread::Builder::new()
            .name("agent-log".into())
            .spawn(move || {
                let shared = writer.shared.clone();
                let run = AssertUnwindSafe(|| writer.run(queue));
                // Otherwise the screen would keep saying that it records.
                if catch_unwind(run).is_err() {
                    shared.enabled.store(false, Ordering::Release);
                    shared.notify();
                }
            })
            .is_err()
        {
            shared.enabled.store(false, Ordering::Release);
        }
        Arc::new(Self {
            shared,
            items,
            toggle: Mutex::new(()),
        })
    }
    pub(crate) fn set_host(&self, host: Weak<dyn LogHost>) {
        let _ = self.shared.host.set(host);
    }
    fn send(&self, item: Item) -> bool {
        self.items.send(item).is_ok()
    }
    /// Tells the host the current status.
    pub(crate) fn notify(&self) {
        self.shared.notify();
    }
    pub(crate) fn register(&self, id: SessionId, meta: ShellMeta) {
        self.send(Item::Register(id, meta));
    }
    pub(crate) fn forget(&self, id: SessionId) {
        self.send(Item::Forget(id));
    }
    /// False when the log thread is gone; nothing is recorded then.
    pub(crate) fn set_enabled(&self, enabled: bool) -> bool {
        let running = {
            let _order = self.toggle.lock().unwrap();
            // The writer must already accept items when the first one is queued.
            let accepted = !enabled || self.send(Item::Enabled(true));
            self.shared
                .enabled
                .store(enabled && accepted, Ordering::Release);
            accepted && (enabled || self.send(Item::Enabled(false)))
        };
        self.notify();
        running
    }
    #[cfg(test)]
    fn status(&self) -> LogStatus {
        self.shared.status()
    }
    /// Blocks until everything queued so far is written; false when `wait` runs out.
    pub(crate) fn finish(&self, wait: Duration) -> bool {
        let (done, finished) = mpsc::channel();
        self.send(Item::Finish(done));
        finished.recv_timeout(wait).is_ok()
    }
}
impl Recorder for AgentLog {
    fn session(&self, id: SessionId) -> Box<dyn SessionRecorder> {
        Box::new(ShellRecorder {
            id,
            shared: self.shared.clone(),
            items: self.items.clone(),
            gap: false,
        })
    }
}
struct ShellRecorder {
    id: SessionId,
    shared: Arc<Shared>,
    items: Sender<Item>,
    gap: bool,
}
impl ShellRecorder {
    fn enabled(&mut self) -> bool {
        let enabled = self.shared.enabled.load(Ordering::Acquire);
        self.gap &= enabled;
        enabled
    }
    fn mark_gap(&mut self, owner: ConnectionId) {
        if std::mem::take(&mut self.gap) {
            let _ = self.items.send(Item::Gap(self.id, owner));
        }
    }
    fn content(&mut self, owner: ConnectionId, bytes: &[u8], item: impl FnOnce(Vec<u8>) -> Item) {
        if !self.enabled() {
            return;
        }
        let cost = bytes.len() + ITEM_COST;
        if self.shared.queued.fetch_add(cost, Ordering::AcqRel) + cost > MAX_QUEUED {
            self.shared.queued.fetch_sub(cost, Ordering::AcqRel);
            self.gap = true;
            return;
        }
        self.mark_gap(owner);
        let _ = self.items.send(item(bytes.to_vec()));
    }
}
impl SessionRecorder for ShellRecorder {
    fn started(&mut self, owner: ConnectionId) {
        if self.enabled() {
            let _ = self.items.send(Item::Started(self.id, owner));
        }
    }
    fn output(&mut self, owner: ConnectionId, columns: u16, bytes: &[u8]) {
        let id = self.id;
        self.content(owner, bytes, |b| Item::Output(id, owner, columns, b));
    }
    fn input(&mut self, owner: ConnectionId, id: RequestId, bytes: &[u8], outcome: InputOutcome) {
        let shell = self.id;
        self.content(owner, bytes, |b| Item::Input(shell, owner, id, b, outcome));
    }
    fn ended(&mut self, owner: ConnectionId, end: ControlEnd) {
        if self.enabled() {
            self.mark_gap(owner);
            let _ = self.items.send(Item::Ended(self.id, end));
        }
    }
}
struct OpenFile {
    name: String,
    out: BufWriter<Box<dyn Write + Send>>,
    size: u64,
}
struct Shell {
    meta: ShellMeta,
    file: Option<OpenFile>,
    // Names every file of this shell; set when the first one is created.
    first: Option<LocalTime>,
    parts: u32,
    segment: Option<TextLines>,
    failed: bool,
}
struct Writer {
    shared: Arc<Shared>,
    store: Box<dyn LogStore>,
    clock: Clock,
    max_file: u64,
    enabled: bool,
    shells: BTreeMap<SessionId, Shell>,
}
impl Writer {
    fn run(mut self, queue: Receiver<Item>) {
        self.store.prune(&BTreeSet::new());
        loop {
            let item = match queue.try_recv() {
                Ok(item) => item,
                Err(TryRecvError::Empty) => {
                    self.flush();
                    match queue.recv() {
                        Ok(item) => item,
                        Err(_) => return,
                    }
                }
                Err(TryRecvError::Disconnected) => return self.flush(),
            };
            let cost = match &item {
                Item::Output(_, _, _, bytes) | Item::Input(_, _, _, bytes, _) => {
                    bytes.len() + ITEM_COST
                }
                _ => 0,
            };
            self.handle(item);
            self.shared.queued.fetch_sub(cost, Ordering::AcqRel);
        }
    }
    fn handle(&mut self, item: Item) {
        match item {
            Item::Register(id, meta) => {
                self.shells.insert(
                    id,
                    Shell {
                        meta,
                        file: None,
                        first: None,
                        parts: 0,
                        segment: None,
                        failed: false,
                    },
                );
            }
            Item::Forget(id) => {
                self.set_failed(id, false);
                self.shells.remove(&id);
            }
            Item::Enabled(enabled) => {
                self.enabled = enabled;
                if !enabled {
                    let line = format::disabled(&(self.clock)());
                    for id in self.shells.keys().copied().collect::<Vec<_>>() {
                        self.end(id, line.clone());
                        self.set_failed(id, false);
                    }
                }
            }
            Item::Finish(done) => {
                self.flush();
                let _ = done.send(());
            }
            // Queued by a caller that had just seen the log enabled.
            _ if !self.enabled => {}
            Item::Started(id, owner) => {
                if let Some(shell) = self.shells.get_mut(&id) {
                    shell.failed = false;
                    let line =
                        format::started(&(self.clock)(), self.owner(owner).as_deref(), owner);
                    self.begin(id, line);
                }
            }
            Item::Gap(id, owner) => {
                self.join(id, owner);
                self.partial(id);
                let line = format::gap(&(self.clock)());
                self.write(id, &line);
            }
            Item::Output(id, owner, columns, bytes) => {
                self.join(id, owner);
                let mut lines = Vec::new();
                if let Some(text) = self.segment(id) {
                    text.push(columns, &bytes, &mut lines);
                }
                self.output(id, lines);
            }
            Item::Input(id, owner, request, payload, outcome) => {
                self.join(id, owner);
                let line = format::input(&(self.clock)(), request, &payload, outcome);
                self.write(id, &line);
            }
            Item::Ended(id, end) => {
                let line = format::ended(&(self.clock)(), end);
                self.end(id, line);
                if let (ControlEnd::Closed(_), Some(shell)) = (end, self.shells.get_mut(&id)) {
                    shell.file = None;
                }
            }
        }
    }
    fn owner(&self, owner: ConnectionId) -> Option<String> {
        self.shared.host()?.owner_name(owner)
    }
    fn segment(&mut self, id: SessionId) -> Option<&mut TextLines> {
        self.shells.get_mut(&id)?.segment.as_mut()
    }
    fn begin(&mut self, id: SessionId, line: String) {
        if let Some(shell) = self.shells.get_mut(&id) {
            shell.segment = Some(TextLines::new());
            // The user may have deleted it; an open handle would swallow the records.
            if shell
                .file
                .as_ref()
                .is_some_and(|f| !self.store.exists(&f.name))
            {
                shell.file = None;
            }
        }
        self.write(id, &line);
        // Written through, so that success is only reported when the disk took it.
        let written = self
            .shells
            .get_mut(&id)
            .and_then(|s| s.file.as_mut())
            .map(|f| f.out.flush());
        if matches!(written, Some(Err(_))) {
            self.fail(id);
        }
        if self.shells.get(&id).is_some_and(|s| !s.failed) {
            self.set_failed(id, false);
        }
    }
    /// Opens a segment when the agent already had the shell before logging began.
    fn join(&mut self, id: SessionId, owner: ConnectionId) {
        if self.segment(id).is_none() {
            let line = format::joined(&(self.clock)(), self.owner(owner).as_deref(), owner);
            self.begin(id, line);
        }
    }
    fn partial(&mut self, id: SessionId) {
        let mut lines = Vec::new();
        if let Some(text) = self.segment(id) {
            text.finish(&mut lines);
        }
        self.output(id, lines);
    }
    fn end(&mut self, id: SessionId, line: String) {
        self.partial(id);
        if self
            .shells
            .get_mut(&id)
            .is_some_and(|s| s.segment.take().is_some())
        {
            self.write(id, &line);
        }
    }
    fn output(&mut self, id: SessionId, lines: Vec<String>) {
        for line in lines {
            // The prefix keeps remote text from imitating our own records.
            self.write(id, &format!("| {line}"));
        }
    }
    fn write(&mut self, id: SessionId, line: &str) {
        let Some(shell) = self.shells.get(&id) else {
            return;
        };
        if shell.failed {
            return;
        }
        if self.try_write(id, line).is_err() {
            self.fail(id);
        }
    }
    fn try_write(&mut self, id: SessionId, line: &str) -> io::Result<()> {
        let size = line.len() as u64 + 1;
        let shell = self.shells.get_mut(&id).expect("caller checked");
        if let Some(file) = &mut shell.file {
            if file.size + size > self.max_file {
                file.out.flush()?;
                shell.file = None;
            }
        }
        if shell.file.is_none() {
            let now = (self.clock)();
            let first = *shell.first.get_or_insert(now);
            shell.parts += 1;
            let name = format::file_name(&first, &shell.meta, id, shell.parts);
            let mut file = OpenFile {
                out: BufWriter::new(self.store.create(&name)?),
                name,
                size: 0,
            };
            let header = format::header(&now, &shell.meta, id);
            writeln!(file.out, "{header}")?;
            file.size = header.len() as u64 + 1;
            shell.file = Some(file);
            let active = self
                .shells
                .values()
                .filter_map(|s| Some(s.file.as_ref()?.name.clone()))
                .collect();
            self.store.prune(&active);
        }
        let shell = self.shells.get_mut(&id).expect("caller checked");
        let file = shell.file.as_mut().expect("opened above");
        writeln!(file.out, "{line}")?;
        file.size += size;
        Ok(())
    }
    fn fail(&mut self, id: SessionId) {
        if let Some(shell) = self.shells.get_mut(&id) {
            shell.failed = true;
            if let Some(file) = shell.file.take() {
                // Dropping the buffer would retry the write that just failed.
                let _ = file.out.into_parts();
            }
        }
        self.set_failed(id, true);
    }
    fn set_failed(&mut self, id: SessionId, failed: bool) {
        if let (false, Some(shell)) = (failed, self.shells.get_mut(&id)) {
            shell.failed = false;
        }
        let changed = {
            let mut set = lock(&self.shared.failed);
            if failed {
                set.insert(id)
            } else {
                set.remove(&id)
            }
        };
        if changed {
            self.shared.notify();
        }
    }
    fn flush(&mut self) {
        let failed: Vec<_> = self
            .shells
            .iter_mut()
            .filter_map(|(id, shell)| shell.file.as_mut()?.out.flush().is_err().then_some(*id))
            .collect();
        for id in failed {
            self.fail(id);
        }
    }
}
