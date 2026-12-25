use crate::{agent_bridge_tests::*, dto::*, *};
use baton_core::{ConnectionId, State, limits};
use std::sync::Arc;
struct Quiet;
impl EventSink for Quiet {
    fn emit(&self, _: UiEvent) -> Result<(), AppError> {
        Ok(())
    }
}
/// A shell whose screen has stopped finishing frames.
async fn stuck() -> (Arc<AppService>, Id, baton_core::SessionHandle) {
    let connector = Arc::new(ConnectorFixture(Arc::default()));
    let app = AppService::with_connector(connector, Arc::new(Quiet));
    let (id, handle) = session(&app, "web1").await;
    let reader = handle.clone();
    tokio::spawn(async move { while reader.receive(vec![b'x'; 32768]).await.is_ok() {} });
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    (app, id, handle)
}
#[tokio::test(start_paused = true)]
async fn a_shell_closed_by_a_stuck_screen_reports_why() {
    let (app, id, handle) = stuck().await;
    assert_eq!(app.list()[0].close_reason, None);
    let mut changed = handle.subscribe();
    while changed.borrow_and_update().state != State::Closed {
        tokio::time::timeout(limits::UI_STALL * 2, changed.changed())
            .await
            .unwrap()
            .unwrap();
    }
    assert_eq!(
        app.list()[0].close_reason.as_deref(),
        Some("output_overload")
    );
    let (other, _) = session(&app, "web2").await;
    app.close(other).unwrap();
    let closed = app.list().into_iter().find(|s| s.id == other).unwrap();
    assert_eq!(
        (closed.state.as_str(), closed.close_reason),
        ("closed", None)
    );
    assert_ne!(id, other);
    app.shutdown().await;
}
#[tokio::test(start_paused = true)]
async fn handoff_during_a_backlog_is_refused_with_its_own_code() {
    let (app, id, handle) = stuck().await;
    app.runtime
        .ensure_connection(ConnectionId::from_u128(7))
        .unwrap();
    let request = HandoffRequest {
        id,
        expected_epoch: handle.snapshot().await.epoch,
        connection_id: Id(7),
    };
    let refused = app.handoff_session(request).await.unwrap_err();
    assert_eq!(refused.code, "OutputBacklog");
    assert_eq!(app.list()[0].state, "user_owned");
    app.shutdown().await;
}
