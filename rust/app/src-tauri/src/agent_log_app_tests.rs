use crate::{agent_bridge_tests::*, dto::*, *};
use baton_core::{ConnectionId, InputCall, Principal, RequestId, SafeInt, State, StreamId};
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
const AGENT: ConnectionId = ConnectionId::from_u128(7);
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let id = crate::ids::fresh().unwrap().0;
        Self(std::env::temp_dir().join(format!("baton-log-app-{id:032x}")))
    }
    fn logs(&self) -> Vec<String> {
        fs::read_dir(self.0.join("logs"))
            .map(|entries| {
                entries
                    .map(|e| fs::read_to_string(e.unwrap().path()).unwrap())
                    .collect()
            })
            .unwrap_or_default()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
        let _ = fs::remove_file(&self.0);
    }
}
#[derive(Default)]
struct Events(Mutex<Vec<String>>);
impl EventSink for Events {
    fn emit(&self, event: UiEvent) -> Result<(), AppError> {
        let text = serde_json::to_string(&event).unwrap();
        if text.contains("agent_log") {
            self.0.lock().unwrap().push(text);
        }
        Ok(())
    }
}
fn app(temp: &Temp, sink: Arc<Events>) -> (Arc<AppService>, Arc<Writes>) {
    let writes = Arc::new(Writes::default());
    let connector = Arc::new(ConnectorFixture(writes.clone()));
    (
        AppService::with_agent_log(connector, sink, temp.0.clone()),
        writes,
    )
}
async fn settled(handle: &baton_core::SessionHandle, state: State) -> SafeInt {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let snapshot = handle.snapshot().await;
            if snapshot.state == state {
                return snapshot.epoch;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap()
}
#[tokio::test(flavor = "multi_thread")]
async fn only_the_agent_segment_reaches_the_file() {
    let temp = Temp::new();
    let (app, writes) = app(&temp, Arc::default());
    app.set_agent_log(true).unwrap();
    let (id, handle) = session(&app, "web1").await;
    let binding = app.bind(id).await.unwrap();
    handle.receive(b"USER-1\r\n".to_vec()).await.unwrap();
    app.runtime.ensure_connection(AGENT).unwrap();
    app.set_connection_name(Id(7), "이슈 정리".into());
    handle.handoff(AGENT, StreamId::from_u128(1)).await.unwrap();
    let epoch = settled(&handle, State::AgentOwned).await;
    let request_id = RequestId::from_u128(1);
    let principal = Principal::Agent(AGENT);
    handle
        .submit(InputCall {
            principal,
            epoch,
            request_id,
            payload: b"ls".to_vec(),
        })
        .await
        .unwrap();
    handle
        .wait_input_result(principal, epoch, request_id)
        .await
        .unwrap();
    handle.receive(b"AGENT\r\n".to_vec()).await.unwrap();
    handle.reclaim().await.unwrap();
    let epoch = settled(&handle, State::UserOwned).await;
    app.user_input(UserInput {
        binding,
        epoch,
        input_seq: SafeInt::new(1).unwrap(),
        data: b"USER-SECRET".to_vec(),
    })
    .await
    .unwrap();
    handle.receive(b"USER-2\r\n".to_vec()).await.unwrap();
    app.shutdown().await;
    assert!(writes.0.lock().unwrap().contains(&b"USER-SECRET".to_vec()));
    let logs = temp.logs();
    assert_eq!(logs.len(), 1);
    assert!(!logs[0].contains("USER-"), "{}", logs[0]);
    for expected in [
        "web1 (test@fixture.invalid:22)",
        "\"이슈 정리\"",
        "] ls → 전달됨",
        "| AGENT",
        "사용자가 회수",
    ] {
        assert!(logs[0].contains(expected), "{expected}: {}", logs[0]);
    }
}
#[tokio::test(flavor = "multi_thread")]
async fn exit_during_agent_control_is_written_before_shutdown_returns() {
    let temp = Temp::new();
    let (app, _) = app(&temp, Arc::default());
    app.set_agent_log(true).unwrap();
    let (_, handle) = session(&app, "web1").await;
    app.runtime.ensure_connection(AGENT).unwrap();
    handle.handoff(AGENT, StreamId::from_u128(1)).await.unwrap();
    settled(&handle, State::AgentOwned).await;
    handle.receive(b"unfinished".to_vec()).await.unwrap();
    let begun = Instant::now();
    app.shutdown().await;
    assert!(begun.elapsed() < Duration::from_secs(2));
    let log = &temp.logs()[0];
    assert!(log.contains("| unfinished\n"), "{log}");
    assert!(
        log.trim_end().ends_with("에이전트 제어 끝 · Baton 종료"),
        "{log}"
    );
}
#[tokio::test(flavor = "multi_thread")]
async fn the_setting_survives_a_restart_and_is_sent_to_the_screen() {
    let temp = Temp::new();
    let sink = Arc::new(Events::default());
    let (first, _) = app(&temp, sink.clone());
    first.start_frontend().unwrap();
    first.set_agent_log(true).unwrap();
    first.shutdown().await;
    let (second, _) = app(&temp, sink.clone());
    second.start_frontend().unwrap();
    assert_eq!(
        *sink.0.lock().unwrap(),
        [
            r#"{"type":"agent_log","enabled":false,"failed":[]}"#,
            r#"{"type":"agent_log","enabled":true,"failed":[]}"#,
            r#"{"type":"agent_log","enabled":true,"failed":[]}"#
        ]
    );
    assert!(!temp.0.join("logs").exists(), "no records, no folder");
    second.shutdown().await;
}
#[tokio::test]
async fn failed_setting_save_keeps_the_previous_state() {
    let temp = Temp::new();
    fs::write(&temp.0, b"not a folder").unwrap();
    let sink = Arc::new(Events::default());
    let (app, _) = app(&temp, sink.clone());
    app.start_frontend().unwrap();
    assert_eq!(
        app.set_agent_log(true),
        Err(AppError::new("agent_log_setting_not_saved"))
    );
    assert!(!sink.0.lock().unwrap().concat().contains("true"));
    app.shutdown().await;
}
struct Stuck;
impl std::io::Write for Stuck {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        loop {
            std::thread::park();
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl crate::agent_log::LogStore for Stuck {
    fn create(&mut self, _: &str) -> std::io::Result<Box<dyn std::io::Write + Send>> {
        Ok(Box::new(Stuck))
    }
    fn exists(&self, _: &str) -> bool {
        true
    }
    fn prune(&mut self, _: &std::collections::BTreeSet<String>) {}
}
#[tokio::test(flavor = "multi_thread")]
async fn shutdown_is_bounded_when_logging_is_stuck() {
    let temp = Temp::new();
    let connector = Arc::new(ConnectorFixture(Arc::default()));
    let app =
        AppService::with_log_store(connector, Arc::new(Sink), temp.0.clone(), Box::new(Stuck));
    app.set_agent_log(true).unwrap();
    let (_, handle) = session(&app, "web1").await;
    app.runtime.ensure_connection(AGENT).unwrap();
    handle.handoff(AGENT, StreamId::from_u128(1)).await.unwrap();
    settled(&handle, State::AgentOwned).await;
    let begun = Instant::now();
    app.shutdown().await;
    assert!(begun.elapsed() < Duration::from_secs(4));
}
#[tokio::test]
async fn an_app_without_a_log_refuses_to_enable_it() {
    let writes = Arc::new(Writes::default());
    let app = AppService::with_connector(Arc::new(ConnectorFixture(writes)), Arc::new(Sink));
    assert_eq!(
        app.set_agent_log(true),
        Err(AppError::new("agent_log_unavailable"))
    );
}
