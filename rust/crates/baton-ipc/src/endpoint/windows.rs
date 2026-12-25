use super::*;
use std::{
    fs::File,
    io::{Read, Write},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, Cryptography::*, *},
    Storage::FileSystem::*,
    System::{Threading::*, WindowsProgramming::*},
};

#[cfg_attr(any(test, feature = "endpoint-diagnostics"), track_caller)]
fn failure() -> WireError {
    #[cfg(any(test, feature = "endpoint-diagnostics"))]
    diagnostics::record_startup_failure("validation_or_unclassified", None);
    WireError::new(ErrorCode::AuthenticationFailed)
}
fn wide(s: impl AsRef<std::ffi::OsStr>) -> Result<Vec<u16>, WireError> {
    let mut s: Vec<u16> = s.as_ref().encode_wide().collect();
    if s.contains(&0) {
        return Err(failure());
    }
    s.push(0);
    Ok(s)
}
struct Local(*mut std::ffi::c_void);
impl Drop for Local {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                LocalFree(self.0);
            }
        }
    }
}
struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
struct Security {
    descriptor: Local,
    sid: Vec<u32>,
}
impl Security {
    fn current() -> Result<Self, WireError> {
        unsafe {
            let mut raw = null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) == 0 {
                return Err(failure());
            }
            let token = Handle(raw);
            let mut length = 0;
            GetTokenInformation(token.0, TokenUser, null_mut(), 0, &mut length);
            if length == 0 || length > 65536 {
                return Err(failure());
            }
            let mut buffer = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
            if GetTokenInformation(
                token.0,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                length,
                &mut length,
            ) == 0
            {
                return Err(failure());
            }
            let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
            let sid_len = GetLengthSid(user.User.Sid);
            let mut sid = vec![0u32; (sid_len as usize).div_ceil(4)];
            if CopySid(sid_len, sid.as_mut_ptr().cast(), user.User.Sid) == 0 {
                return Err(failure());
            }
            let mut text = null_mut();
            if ConvertSidToStringSidW(sid.as_ptr().cast_mut().cast(), &mut text) == 0 {
                return Err(failure());
            }
            let text_owner = Local(text.cast());
            let mut n = 0;
            while *text.add(n) != 0 {
                n += 1;
            }
            let sid_text =
                String::from_utf16(std::slice::from_raw_parts(text, n)).map_err(|_| failure())?;
            drop(text_owner);
            let sddl = wide(format!("O:{sid_text}D:P(A;OICI;FA;;;{sid_text})"))?;
            let mut sd = null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut sd,
                null_mut(),
            ) == 0
            {
                return Err(failure());
            }
            Ok(Self {
                descriptor: Local(sd),
                sid,
            })
        }
    }
    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.descriptor.0,
            bInheritHandle: 0,
        }
    }
    fn validate(&self, file: &File) -> Result<(), WireError> {
        unsafe {
            let mut owner = null_mut();
            let mut acl = null_mut();
            let mut sd = null_mut();
            if GetSecurityInfo(
                file.as_raw_handle().cast(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                &mut acl,
                null_mut(),
                &mut sd,
            ) != 0
            {
                return Err(failure());
            }
            let _sd = Local(sd);
            let sid = self.sid.as_ptr().cast_mut().cast();
            if owner.is_null() || EqualSid(owner, sid) == 0 || acl.is_null() {
                return Err(failure());
            }
            let mut control = 0;
            let mut revision = 0;
            if GetSecurityDescriptorControl(sd, &mut control, &mut revision) == 0
                || control & SE_DACL_PROTECTED == 0
                || (*acl).AceCount != 1
            {
                return Err(failure());
            }
            let mut ace = null_mut();
            if GetAce(acl, 0, &mut ace) == 0 {
                return Err(failure());
            }
            let allow = &*ace.cast::<ACCESS_ALLOWED_ACE>();
            // ACCESS_ALLOWED_ACE_TYPE is zero in the Windows ACE_HEADER ABI.
            if allow.Header.AceType != 0
                || u32::from(allow.Header.AceFlags) & INHERIT_ONLY_ACE != 0
                || EqualSid((&allow.SidStart as *const u32).cast_mut().cast(), sid) == 0
                || allow.Mask & FILE_ALL_ACCESS != FILE_ALL_ACCESS
            {
                return Err(failure());
            }
            Ok(())
        }
    }
    fn open(
        &self,
        path: &Path,
        access: u32,
        share: u32,
        creation: u32,
        directory: bool,
    ) -> Result<File, WireError> {
        check_path(path)?;
        let name = wide(path)?;
        let attrs = self.attributes();
        let flags = FILE_FLAG_OPEN_REPARSE_POINT
            | if directory {
                FILE_FLAG_BACKUP_SEMANTICS
            } else {
                0
            };
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                access | READ_CONTROL,
                share,
                &attrs,
                creation,
                flags,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            let code = unsafe { GetLastError() };
            #[cfg(any(test, feature = "endpoint-diagnostics"))]
            diagnostics::record_startup_failure("CreateFileW", Some(code as i32));
            return Err(
                if code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND {
                    WireError::new(ErrorCode::AppOffline)
                } else {
                    failure()
                },
            );
        }
        let file = unsafe { File::from_raw_handle(handle) };
        let mut info = unsafe { std::mem::zeroed::<BY_HANDLE_FILE_INFORMATION>() };
        if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0
            || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        {
            return Err(failure());
        }
        self.validate(&file)?;
        Ok(file)
    }
    fn directory(&self, path: &Path) -> Result<File, WireError> {
        check_path(path)?;
        let name = wide(path)?;
        let attrs = self.attributes();
        if unsafe { CreateDirectoryW(name.as_ptr(), &attrs) } == 0
            && unsafe { GetLastError() } != ERROR_ALREADY_EXISTS
        {
            return Err(failure());
        }
        self.open(
            path,
            GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            OPEN_EXISTING,
            true,
        )
    }
}
fn check_path(path: &Path) -> Result<(), WireError> {
    use std::os::windows::fs::MetadataExt;
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(failure());
    }
    for ancestor in path.ancestors() {
        match std::fs::symlink_metadata(ancestor) {
            Ok(m) if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
                return Err(failure());
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(failure()),
        }
    }
    Ok(())
}
fn crypt(bytes: &[u8], protect: bool) -> Result<Zeroizing<Vec<u8>>, WireError> {
    unsafe {
        let input = CRYPT_INTEGER_BLOB {
            cbData: bytes.len().try_into().map_err(|_| failure())?,
            pbData: bytes.as_ptr().cast_mut(),
        };
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: null_mut(),
        };
        let success = if protect {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if success == 0 {
            return Err(failure());
        }
        let _allocated = Local(output.pbData.cast());
        let data = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = Zeroizing::new(data.to_vec());
        data.zeroize();
        Ok(result)
    }
}
pub struct EndpointLease {
    dir: PathBuf,
    discovery: Discovery,
    _lock: File,
    _directory: File,
    first: Option<NamedPipeServer>,
}
impl EndpointLease {
    pub fn publish(dir: &Path, app: WireId) -> Result<Self, WireError> {
        Self::publish_with_secret(dir, app, Secret::generate)
    }
    fn publish_with_secret(
        dir: &Path,
        app: WireId,
        generate: impl FnOnce() -> Result<Secret, WireError>,
    ) -> Result<Self, WireError> {
        let security = Security::current()?;
        let directory = security.directory(dir)?;
        let lock = security.open(
            &dir.join("app.lock"),
            GENERIC_READ | GENERIC_WRITE,
            0,
            OPEN_ALWAYS,
            false,
        )?;
        let discovery = Discovery {
            contract_version: crate::CONTRACT_VERSION,
            app_instance_id: app,
            pipe_name: format!("\\\\.\\pipe\\baton-rust-v2-{:032x}", app.as_u128()),
            secret: generate().inspect_err(|_error| {
                #[cfg(any(test, feature = "endpoint-diagnostics"))]
                diagnostics::record_startup_failure("secret.generate", None);
            })?,
        };
        let first = pipe(&discovery.pipe_name, true)?;
        let mut lease = Self {
            dir: dir.to_owned(),
            discovery,
            _lock: lock,
            _directory: directory,
            first: Some(first),
        };
        lease.publish_file(&security)?;
        Ok(lease)
    }
    fn publish_file(&mut self, security: &Security) -> Result<(), WireError> {
        let target = self.dir.join("endpoint.bin");
        if target.exists() {
            security.open(&target, GENERIC_READ, FILE_SHARE_READ, OPEN_EXISTING, false)?;
        }
        let temporary = self.dir.join(format!(
            "{:032x}.tmp",
            self.discovery.app_instance_id.as_u128()
        ));
        let result = (|| {
            let mut file = security.open(&temporary, GENERIC_WRITE, 0, CREATE_NEW, false)?;
            let clear = Zeroizing::new(serde_json::to_vec(&self.discovery).map_err(|_| failure())?);
            let encrypted = crypt(&clear, true)?;
            file.write_all(&encrypted).map_err(|_| failure())?;
            file.sync_all().map_err(|_| failure())?;
            drop(file);
            // Reopen without write access so readers can open the published
            // name immediately, even before this rename handle is dropped.
            let file = security.open(
                &temporary,
                DELETE,
                FILE_SHARE_READ | FILE_SHARE_DELETE,
                OPEN_EXISTING,
                false,
            )?;
            replace_discovery(&file, &target)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(temporary);
        }
        result
    }
    pub fn discovery(&self) -> &Discovery {
        &self.discovery
    }
    pub fn take_first_pipe(&mut self) -> Option<NamedPipeServer> {
        self.first.take()
    }
    pub fn next_pipe(&self) -> Result<NamedPipeServer, WireError> {
        pipe(&self.discovery.pipe_name, false)
    }
}
fn replace_discovery(file: &File, target: &Path) -> Result<(), WireError> {
    let name = wide(target)?;
    let name_bytes = (name.len() - 1).checked_mul(2).ok_or_else(failure)?;
    let length = size_of::<FILE_RENAME_INFO>()
        .checked_add(name.len().checked_mul(2).ok_or_else(failure)?)
        .ok_or_else(failure)?;
    let length_u32 = u32::try_from(length).map_err(|_| failure())?;
    // Typed storage supplies the ABI alignment and room for the variable
    // length UTF-16 name (including its terminator). No references into the
    // trailing one-element FileName field are used for the extended copy.
    let mut storage =
        vec![FILE_RENAME_INFO::default(); length.div_ceil(size_of::<FILE_RENAME_INFO>())];
    let info = storage.as_mut_ptr();
    unsafe {
        (*info).Anonymous.Flags =
            FILE_RENAME_FLAG_REPLACE_IF_EXISTS | FILE_RENAME_FLAG_POSIX_SEMANTICS;
        (*info).FileNameLength = u32::try_from(name_bytes).map_err(|_| failure())?;
        let destination = info
            .cast::<u8>()
            .add(std::mem::offset_of!(FILE_RENAME_INFO, FileName))
            .cast::<u16>();
        std::ptr::copy_nonoverlapping(name.as_ptr(), destination, name.len());
        // POSIX replacement keeps existing read handles on their old snapshot.
        // Unsupported filesystems/OS versions fail closed; no delete-then-move.
        if SetFileInformationByHandle(
            file.as_raw_handle(),
            FileRenameInfoEx,
            info.cast(),
            length_u32,
        ) == 0
        {
            return Err(failure());
        }
    }
    Ok(())
}
impl Drop for EndpointLease {
    fn drop(&mut self) {
        if load_endpoint(&self.dir)
            .is_ok_and(|d| d.app_instance_id == self.discovery.app_instance_id)
        {
            let _ = std::fs::remove_file(self.dir.join("endpoint.bin"));
        }
    }
}
fn pipe(name: &str, first: bool) -> Result<NamedPipeServer, WireError> {
    let security = Security::current()?;
    let mut attrs = security.attributes();
    unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(
                name,
                (&mut attrs as *mut SECURITY_ATTRIBUTES).cast(),
            )
    }
    .map_err(|error| {
        #[cfg(any(test, feature = "endpoint-diagnostics"))]
        diagnostics::record_startup_failure("named_pipe.create", error.raw_os_error());
        let _ = error;
        failure()
    })
}
fn open_discovery(security: &Security, dir: &Path) -> Result<File, WireError> {
    // Readers hold an immutable snapshot. Permit atomic replacement/removal of
    // its directory entry while still denying writes to the opened file.
    security.open(
        &dir.join("endpoint.bin"),
        GENERIC_READ,
        FILE_SHARE_READ | FILE_SHARE_DELETE,
        OPEN_EXISTING,
        false,
    )
}
pub fn load_endpoint(dir: &Path) -> Result<Discovery, WireError> {
    let security = Security::current()?;
    let _directory = security.open(
        dir,
        GENERIC_READ,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
        OPEN_EXISTING,
        true,
    )?;
    let file = open_discovery(&security, dir)?;
    if file.metadata().map_err(|_| failure())?.len() > 16384 {
        return Err(failure());
    }
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(16385)
        .read_to_end(&mut bytes)
        .map_err(|_| failure())?;
    if bytes.len() > 16384 {
        return Err(failure());
    }
    let clear = crypt(&bytes, false)?;
    let value: Discovery = serde_json::from_slice(&clear).map_err(|_| failure())?;
    if value.contract_version != crate::CONTRACT_VERSION {
        return Err(WireError::new(ErrorCode::ProtocolMismatch));
    }
    if value.pipe_name
        != format!(
            "\\\\.\\pipe\\baton-rust-v2-{:032x}",
            value.app_instance_id.as_u128()
        )
    {
        return Err(failure());
    }
    Ok(value)
}
/// Create only the two application-owned directories, with a protected DACL
/// at creation. Existing directories must already satisfy the same policy.
pub fn prepare_endpoint_dir(local_app_data: &Path) -> Result<PathBuf, WireError> {
    let security = Security::current()?;
    let root = local_app_data.join("BatonRust");
    let _root_handle = security.directory(&root)?;
    let dir = root.join("v2");
    let _dir_handle = security.directory(&dir)?;
    Ok(dir)
}
/// Creates `path` readable by the current user only, or checks that it already
/// is. Its parent must exist and keeps its own permissions.
pub fn prepare_private_dir(path: &Path) -> Result<(), WireError> {
    Security::current()?.directory(path).map(drop)
}
#[cfg(test)]
mod tests {
    use super::*;
    use diagnostics::take_startup_failure;
    #[test]
    fn private_dir_is_reusable_and_rejects_open_folders_and_links() {
        let root = test_dir().join("private-dir");
        std::fs::create_dir_all(&root).unwrap();
        let private = root.join("logs");
        prepare_private_dir(&private).unwrap();
        std::fs::write(private.join("a.log"), b"x").unwrap();
        prepare_private_dir(&private).unwrap();
        let open = root.join("open");
        std::fs::create_dir(&open).unwrap();
        assert!(prepare_private_dir(&open).is_err());
        let link = root.join("link");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([&link, &private])
            .output()
            .unwrap();
        assert!(made.status.success());
        assert!(prepare_private_dir(&link).is_err());
        std::fs::remove_dir(&link).unwrap();
    }
    #[tokio::test]
    async fn startup_diagnostics_capture_entropy_failure_before_publication() {
        let dir = test_dir();
        take_startup_failure();
        let result = EndpointLease::publish_with_secret(&dir, random_app(), || {
            Err(WireError::new(ErrorCode::AuthenticationFailed))
        });
        assert!(matches!(
            result,
            Err(WireError {
                code: ErrorCode::AuthenticationFailed,
                ..
            })
        ));
        let diagnostic = take_startup_failure().expect("missing entropy failure diagnostic");
        assert_eq!(diagnostic.operation, "secret.generate");
        assert_eq!(diagnostic.os_error, None);
        assert!(dir.join("app.lock").exists());
        assert!(!dir.join("endpoint.bin").exists());
        // Failed startup released its lock, so a later independent attempt works.
        let lease = EndpointLease::publish(&dir, random_app()).unwrap();
        drop(lease);
    }
    #[tokio::test]
    async fn startup_diagnostics_distinguish_directory_lock_from_pipe_collision() {
        let dir = test_dir();
        let app = random_app();
        let lease = EndpointLease::publish(&dir, app).unwrap();
        take_startup_failure();
        assert!(EndpointLease::publish(&dir, random_app()).is_err());
        let lock = take_startup_failure().expect("missing lock failure diagnostic");
        assert_eq!(lock.operation, "CreateFileW");
        assert_eq!(lock.os_error, Some(ERROR_SHARING_VIOLATION as i32));
        assert!(lock.line > 0);
        assert!(
            take_startup_failure().is_none(),
            "diagnostic must be consumed"
        );

        let other_dir = test_dir();
        assert!(EndpointLease::publish(&other_dir, app).is_err());
        let pipe = take_startup_failure().expect("missing pipe failure diagnostic");
        assert_eq!(pipe.operation, "named_pipe.create");
        assert_eq!(pipe.os_error, Some(ERROR_ACCESS_DENIED as i32));
        assert!(pipe.line > 0);
        assert!(!other_dir.join("endpoint.bin").exists());
        drop(lease);
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn fresh_endpoint_startup_in_parallel_bursts() {
        const WORKERS: usize = 9;
        const ROUNDS: usize = 12;
        for round in 0..ROUNDS {
            // Complete fallible setup before any worker enters the barrier:
            // a fixture/RNG failure must not strand already-started workers.
            let inputs: Vec<_> = (0..WORKERS)
                .map(|worker| {
                    let dir = test_dir().with_extension(format!("{:032x}", random_app().as_u128()));
                    (worker, dir, random_app())
                })
                .collect();
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(WORKERS));
            let mut workers = Vec::new();
            for (worker, dir, app) in inputs {
                let barrier = barrier.clone();
                workers.push(tokio::task::spawn_blocking(move || {
                    barrier.wait();
                    take_startup_failure();
                    let lease = EndpointLease::publish(&dir, app).unwrap_or_else(|error| {
                        panic!(
                            "startup round={round} worker={worker} error={error:?} diagnostic={:?}",
                            take_startup_failure()
                        );
                    });
                    assert_eq!(load_endpoint(&dir).unwrap().app_instance_id, app);
                    drop(lease);
                    assert!(!dir.join("endpoint.bin").exists());
                    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
                    assert!(
                        take_startup_failure().is_none(),
                        "successful startup/cleanup recorded a failure"
                    );
                }));
            }
            let mut failures = Vec::new();
            for worker in workers {
                if let Err(error) = worker.await {
                    failures.push(error);
                }
            }
            assert!(
                failures.is_empty(),
                "parallel startup failures: {failures:?}"
            );
        }
    }
    fn random_app() -> WireId {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).unwrap();
        WireId::from_u128(u128::from_le_bytes(bytes))
    }
    #[tokio::test]
    async fn discovery_reader_allows_atomic_replacement_and_keeps_its_snapshot() {
        let dir = test_dir();
        let mut lease = EndpointLease::publish(&dir, random_app()).unwrap();
        let security = Security::current().unwrap();
        let mut reader = open_discovery(&security, &dir).unwrap();
        let original = lease.discovery.secret.clone();
        lease.discovery.secret = Secret::generate().unwrap();
        lease
            .publish_file(&security)
            .expect("active discovery reader must not block atomic publication");
        let mut encrypted = Zeroizing::new(Vec::new());
        reader.read_to_end(&mut encrypted).unwrap();
        let snapshot: Discovery =
            serde_json::from_slice(&crypt(&encrypted, false).unwrap()).unwrap();
        assert!(snapshot.secret.matches(&original));
        assert!(
            load_endpoint(&dir)
                .unwrap()
                .secret
                .matches(&lease.discovery.secret)
        );
    }
    #[tokio::test]
    async fn discovery_reader_allows_owned_endpoint_cleanup_but_not_in_place_write() {
        let dir = test_dir();
        let lease = EndpointLease::publish(&dir, random_app()).unwrap();
        let security = Security::current().unwrap();
        let _reader = open_discovery(&security, &dir).unwrap();
        assert!(
            std::fs::OpenOptions::new()
                .write(true)
                .open(dir.join("endpoint.bin"))
                .is_err()
        );
        drop(lease);
        assert!(
            !dir.join("endpoint.bin").exists(),
            "reader left a stale endpoint after normal shutdown"
        );
    }
    #[tokio::test]
    async fn discovery_reader_survives_100_restarts_in_unicode_directory() {
        let dir = test_dir().with_extension("한글-😀");
        let security = Security::current().unwrap();
        let mut lease = EndpointLease::publish(&dir, random_app()).unwrap();
        for cycle in 0..100 {
            let mut reader = open_discovery(&security, &dir).unwrap();
            let original = lease.discovery.app_instance_id;
            drop(lease);
            lease = EndpointLease::publish(&dir, random_app())
                .unwrap_or_else(|error| panic!("restart {cycle}: {error:?}"));
            let mut encrypted = Zeroizing::new(Vec::new());
            reader.read_to_end(&mut encrypted).unwrap();
            let snapshot: Discovery =
                serde_json::from_slice(&crypt(&encrypted, false).unwrap()).unwrap();
            assert_eq!(snapshot.app_instance_id, original);
            assert_eq!(
                load_endpoint(&dir).unwrap().app_instance_id,
                lease.discovery.app_instance_id
            );
        }
        drop(lease);
        assert!(!dir.join("endpoint.bin").exists());
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            1,
            "only app.lock may remain"
        );
    }
    #[tokio::test]
    async fn failed_replacement_preserves_discovery_and_removes_temporary_file() {
        let dir = test_dir();
        let security = Security::current().unwrap();
        let mut lease = EndpointLease::publish(&dir, random_app()).unwrap();
        let original = lease.discovery.secret.clone();
        let reader = security
            .open(
                &dir.join("endpoint.bin"),
                GENERIC_READ,
                FILE_SHARE_READ,
                OPEN_EXISTING,
                false,
            )
            .unwrap();
        lease.discovery.secret = Secret::generate().unwrap();
        assert_eq!(
            lease.publish_file(&security).unwrap_err().code,
            ErrorCode::AuthenticationFailed
        );
        assert!(load_endpoint(&dir).unwrap().secret.matches(&original));
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            2,
            "failed publication must remove its temporary file"
        );
        drop(reader);
    }
    fn test_dir() -> PathBuf {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../artifacts/phase3-endpoint");
        std::fs::create_dir_all(&root).unwrap();
        root.canonicalize().unwrap().join(format!(
            "unit-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }
    #[test]
    fn acl_access_check_accepts_owner_and_rejects_synthetic_foreign_sid() {
        unsafe {
            let security = Security::current().unwrap();
            let mut manager = null_mut();
            assert_ne!(
                AuthzInitializeResourceManager(
                    AUTHZ_RM_FLAG_NO_AUDIT,
                    None,
                    None,
                    None,
                    null(),
                    &mut manager
                ),
                0
            );
            let mut foreign = null_mut();
            assert_ne!(
                ConvertStringSidToSidW(
                    wide("S-1-5-21-1-2-3-12345").unwrap().as_ptr(),
                    &mut foreign
                ),
                0
            );
            let _foreign = Local(foreign);
            for (sid, allowed) in [
                (security.sid.as_ptr().cast_mut().cast(), true),
                (foreign, false),
            ] {
                let mut context = null_mut();
                assert_ne!(
                    AuthzInitializeContextFromSid(
                        AUTHZ_SKIP_TOKEN_GROUPS,
                        sid,
                        manager,
                        null(),
                        LUID {
                            LowPart: 0,
                            HighPart: 0
                        },
                        null(),
                        &mut context
                    ),
                    0
                );
                let request = AUTHZ_ACCESS_REQUEST {
                    DesiredAccess: FILE_READ_DATA | FILE_WRITE_DATA,
                    ..std::mem::zeroed()
                };
                let mut granted = 0;
                let mut error = 0;
                let mut reply = AUTHZ_ACCESS_REPLY {
                    ResultListLength: 1,
                    GrantedAccessMask: &mut granted,
                    SaclEvaluationResults: null_mut(),
                    Error: &mut error,
                };
                assert_ne!(
                    AuthzAccessCheck(
                        0,
                        context,
                        &request,
                        null_mut(),
                        security.descriptor.0,
                        null(),
                        0,
                        &mut reply,
                        null_mut()
                    ),
                    0
                );
                assert_eq!(error == 0, allowed);
                assert_eq!(granted == request.DesiredAccess, allowed);
                AuthzFreeContext(context);
            }
            AuthzFreeResourceManager(manager);
        }
    }
    #[tokio::test]
    async fn old_lease_does_not_remove_another_instance_discovery() {
        let dir = test_dir();
        let lease = EndpointLease::publish(&dir, WireId::from_u128(810)).unwrap();
        let replacement = Discovery {
            contract_version: crate::CONTRACT_VERSION,
            app_instance_id: WireId::from_u128(811),
            pipe_name: format!("\\\\.\\pipe\\baton-rust-v2-{:032x}", 811),
            secret: Secret::generate().unwrap(),
        };
        let clear = Zeroizing::new(serde_json::to_vec(&replacement).unwrap());
        std::fs::write(dir.join("endpoint.bin"), crypt(&clear, true).unwrap()).unwrap();
        drop(lease);
        assert_eq!(
            load_endpoint(&dir).unwrap().app_instance_id,
            replacement.app_instance_id
        );
    }
    #[tokio::test]
    async fn loose_directory_acl_is_rejected() {
        unsafe {
            let dir = test_dir();
            let security = Security::current().unwrap();
            let file = security.directory(&dir).unwrap();
            let mut sd = null_mut();
            assert_ne!(
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide("D:P(A;OICI;FA;;;WD)").unwrap().as_ptr(),
                    1,
                    &mut sd,
                    null_mut()
                ),
                0
            );
            let _sd = Local(sd);
            let mut acl = null_mut();
            let mut present = 0;
            let mut defaulted = 0;
            assert_ne!(
                GetSecurityDescriptorDacl(sd, &mut present, &mut acl, &mut defaulted),
                0
            );
            // Reopen only this newly-created fixture with WRITE_DAC, never a user directory.
            let handle = CreateFileW(
                wide(&dir).unwrap().as_ptr(),
                GENERIC_READ | WRITE_DAC,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                null_mut(),
            );
            assert_ne!(handle, INVALID_HANDLE_VALUE);
            let handle = Handle(handle);
            assert_eq!(
                SetSecurityInfo(
                    handle.0,
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    acl,
                    null()
                ),
                0
            );
            assert!(security.validate(&file).is_err());
            assert!(EndpointLease::publish(&dir, WireId::from_u128(900)).is_err());
            let mut good_acl = null_mut();
            GetSecurityDescriptorDacl(
                security.descriptor.0,
                &mut present,
                &mut good_acl,
                &mut defaulted,
            );
            assert_eq!(
                SetSecurityInfo(
                    handle.0,
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    null_mut(),
                    null_mut(),
                    good_acl,
                    null()
                ),
                0
            );
        }
    }
    #[test]
    fn reparse_directory_is_rejected_before_opening_endpoint() {
        let root = test_dir();
        std::fs::create_dir(&root).unwrap();
        let target = root.join("target");
        std::fs::create_dir(&target).unwrap();
        let link = root.join("link");
        std::os::windows::fs::symlink_dir(&target, &link)
            .expect("fixture symlink requires Windows developer mode or privilege");
        assert!(check_path(&link.join("endpoint.bin")).is_err());
    }
    #[tokio::test]
    async fn protected_creation_steps() {
        let security = Security::current().expect("current security descriptor");
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../artifacts/phase3-endpoint");
        std::fs::create_dir_all(&root).unwrap();
        let dir = root.canonicalize().unwrap().join(format!(
            "unit-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        check_path(&dir).expect("path");
        let _directory = security.directory(&dir).expect("protected directory");
        let _lock = security
            .open(
                &dir.join("app.lock"),
                GENERIC_READ | GENERIC_WRITE,
                0,
                OPEN_ALWAYS,
                false,
            )
            .expect("lock");
        let _pipe = pipe(
            &format!("\\\\.\\pipe\\baton-test-{}", std::process::id()),
            true,
        )
        .expect("pipe");
        let bytes = crypt(b"test", true).expect("protect");
        assert_eq!(&**crypt(&bytes, false).expect("unprotect"), b"test");
    }
}
