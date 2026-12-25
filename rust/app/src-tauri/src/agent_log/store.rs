use super::format::is_log_name;
use std::{
    collections::BTreeSet,
    fs, io,
    io::Write,
    path::PathBuf,
    time::{Duration, SystemTime},
};
const MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const MAX_TOTAL: u64 = 500 * 1024 * 1024;
pub(crate) trait LogStore: Send {
    /// Creates a new file; an existing one is never opened.
    fn create(&mut self, name: &str) -> io::Result<Box<dyn Write + Send>>;
    fn exists(&self, name: &str) -> bool;
    /// Removes expired and surplus files except the `active` ones.
    fn prune(&mut self, active: &BTreeSet<String>);
}
pub(crate) struct DirStore {
    dir: PathBuf,
    max_age: Duration,
    max_total: u64,
}
impl DirStore {
    pub fn new(dir: PathBuf) -> Self {
        Self::with_limits(dir, MAX_AGE, MAX_TOTAL)
    }
    fn with_limits(dir: PathBuf, max_age: Duration, max_total: u64) -> Self {
        Self {
            dir,
            max_age,
            max_total,
        }
    }
}
/// Creates the log folder if needed. It must be private to the current user.
#[cfg(windows)]
pub(crate) fn prepare(dir: &std::path::Path) -> io::Result<()> {
    if let Some(parent) = dir.parent() {
        fs::create_dir_all(parent)?;
    }
    baton_ipc::endpoint::prepare_private_dir(dir)
        .map_err(|_| io::Error::from(io::ErrorKind::PermissionDenied))
}
#[cfg(not(windows))]
pub(crate) fn prepare(_: &std::path::Path) -> io::Result<()> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}
impl LogStore for DirStore {
    fn create(&mut self, name: &str) -> io::Result<Box<dyn Write + Send>> {
        prepare(&self.dir)?;
        let file = fs::File::create_new(self.dir.join(name))?;
        Ok(Box::new(file))
    }
    fn exists(&self, name: &str) -> bool {
        self.dir.join(name).exists()
    }
    fn prune(&mut self, active: &BTreeSet<String>) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        let now = SystemTime::now();
        let mut total = 0;
        let mut files = Vec::new();
        for entry in entries.flatten() {
            let (Ok(name), Ok(meta)) = (entry.file_name().into_string(), entry.metadata()) else {
                continue;
            };
            if !meta.is_file() || !is_log_name(&name) {
                continue;
            }
            total += meta.len();
            if !active.contains(&name) {
                files.push((meta.modified().unwrap_or(now), meta.len(), entry.path()));
            }
        }
        files.sort();
        for (modified, size, path) in files {
            let expired = now
                .duration_since(modified)
                .is_ok_and(|age| age > self.max_age);
            if (expired || total > self.max_total) && fs::remove_file(path).is_ok() {
                total -= size;
            }
        }
    }
}
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::path::Path;
    const DAY: Duration = Duration::from_secs(86400);
    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let id = crate::ids::fresh().unwrap().0;
            let path = std::env::temp_dir().join(format!("baton-log-test-{id:032x}"));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn logs(&self) -> PathBuf {
            self.0.join("Baton").join("logs")
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn name(n: u32) -> String {
        format!("2026-12-25_140211_web1_{n:012x}.log")
    }
    fn put(dir: &Path, name: &str, bytes: usize, age: Duration) {
        let mut file = fs::File::create(dir.join(name)).unwrap();
        file.write_all(&vec![b'x'; bytes]).unwrap();
        file.set_modified(SystemTime::now() - age).unwrap();
    }
    fn names(dir: &Path) -> BTreeSet<String> {
        fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect()
    }
    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }
    #[test]
    fn prune_removes_expired_then_oldest_until_under_limit() {
        let temp = Temp::new();
        put(&temp.0, &name(1), 1, 31 * DAY);
        put(&temp.0, &name(2), 40, 3 * DAY);
        put(&temp.0, &name(3), 40, 2 * DAY);
        put(&temp.0, &name(4), 40, DAY);
        DirStore::with_limits(temp.0.clone(), 30 * DAY, 100).prune(&BTreeSet::new());
        assert_eq!(names(&temp.0), set(&[&name(3), &name(4)]));
    }
    #[test]
    fn prune_keeps_active_and_foreign_files() {
        let temp = Temp::new();
        put(&temp.0, &name(1), 200, 40 * DAY);
        put(&temp.0, &name(2), 200, 40 * DAY);
        put(&temp.0, "notes.log", 200, 40 * DAY);
        fs::create_dir(temp.0.join(name(3))).unwrap();
        DirStore::with_limits(temp.0.clone(), 30 * DAY, 100).prune(&set(&[&name(1)]));
        assert_eq!(names(&temp.0), set(&[&name(1), "notes.log", &name(3)]));
    }
    #[test]
    fn prune_does_not_create_the_directory() {
        let temp = Temp::new();
        DirStore::new(temp.logs()).prune(&BTreeSet::new());
        assert_eq!(names(&temp.0), set(&[]));
    }
    #[test]
    fn create_never_overwrites() {
        let temp = Temp::new();
        let mut store = DirStore::new(temp.logs());
        store.create(&name(1)).unwrap().write_all(b"first").unwrap();
        assert!(store.create(&name(1)).is_err());
        assert_eq!(fs::read(temp.logs().join(name(1))).unwrap(), b"first");
    }
    #[test]
    fn writing_continues_while_another_reader_has_the_file_open() {
        let temp = Temp::new();
        let mut file = DirStore::new(temp.logs()).create(&name(1)).unwrap();
        file.write_all(b"one").unwrap();
        let reader = fs::File::open(temp.logs().join(name(1))).unwrap();
        file.write_all(b"two").unwrap();
        drop(reader);
        assert_eq!(fs::read(temp.logs().join(name(1))).unwrap(), b"onetwo");
    }
    #[test]
    fn a_directory_open_to_others_is_refused() {
        let temp = Temp::new();
        fs::create_dir_all(temp.logs()).unwrap();
        assert!(DirStore::new(temp.logs()).create(&name(1)).is_err());
        assert_eq!(names(&temp.logs()), set(&[]));
    }
}
