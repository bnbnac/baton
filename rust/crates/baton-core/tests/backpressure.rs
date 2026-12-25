use baton_core::*;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;
use tokio::time::advance;
mod support;
use support::transport::*;

const CHUNK: usize = 32 * 1024;

async fn fill(handle: &SessionHandle, bytes: usize) {
    for _ in 0..bytes / CHUNK {
        handle.receive(vec![b'x'; CHUNK]).await.unwrap();
    }
}
/// Leaves the reader waiting, the way the SSH reader task would be.
fn pause(handle: &SessionHandle) -> tokio::task::JoinHandle<Result<(), CoreError>> {
    let handle = handle.clone();
    tokio::spawn(async move {
        loop {
            handle.receive(vec![b'x'; CHUNK]).await?;
        }
    })
}
async fn settle_tasks() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}
async fn drain(handle: &SessionHandle) -> Vec<u8> {
    let mut seen = Vec::new();
    while let Some(chunk) = handle.next_ui_chunk().await {
        handle.ack_ui(chunk.seq).await.unwrap();
        seen.extend(chunk.bytes);
    }
    seen
}
async fn public_text(f: &RaceFixture, stream: StreamId) -> String {
    let epoch = f.handle.snapshot().await.epoch;
    let call = ReadCall {
        connection: f.connection,
        epoch,
        stream,
        cursor: SafeInt::new(0).unwrap(),
        limit: 32768,
    };
    f.handle.read(call, 0).await.unwrap().text
}
fn close_reason(f: &RaceFixture, id: SessionId) -> Option<CloseReason> {
    f.runtime.close_reason(id)
}
fn only_session(f: &RaceFixture) -> SessionId {
    f.runtime.snapshots()[0].0
}

#[tokio::test(start_paused = true)]
async fn output_far_over_the_ui_limit_arrives_complete_and_keeps_the_shell_open() {
    let f = RaceFixture::agent().await;
    let sent: Vec<u8> = (0..3 * limits::UI_BYTES).map(|i| (i % 251) as u8).collect();
    let (handle, input) = (f.handle.clone(), sent.clone());
    let reader = tokio::spawn(async move {
        for chunk in input.chunks(CHUNK) {
            handle.receive(chunk.to_vec()).await?;
        }
        Ok::<_, CoreError>(())
    });
    let mut seen = Vec::new();
    while seen.len() < sent.len() {
        // One slow frame at a time, always slower than the reader.
        advance(Duration::from_millis(50)).await;
        settle_tasks().await;
        let state = f.handle.snapshot().await.state;
        assert_eq!(state, State::AgentOwned, "after {} bytes", seen.len());
        if let Some(chunk) = f.handle.next_ui_chunk().await {
            f.handle.ack_ui(chunk.seq).await.unwrap();
            seen.extend(chunk.bytes);
        }
    }
    reader.await.unwrap().unwrap();
    assert!(seen == sent, "output changed on the way to the screen");
    f.runtime.shutdown().await;
}
#[tokio::test(start_paused = true)]
async fn reading_pauses_at_the_threshold_and_resumes_on_ack() {
    let f = RaceFixture::agent().await;
    f.handle.receive(vec![b'x'; CHUNK]).await.unwrap();
    let mut full = Box::pin(f.handle.receive(vec![b'x'; CHUNK]));
    for _ in 0..20 {
        assert!(poll_once(full.as_mut()).await.is_pending());
        tokio::task::yield_now().await;
    }
    let first = f.handle.next_ui_chunk().await.unwrap();
    assert!(poll_once(full.as_mut()).await.is_pending());
    f.handle.ack_ui(first.seq).await.unwrap();
    assert_eq!(poll_once(full.as_mut()).await, Poll::Ready(Ok(())));
    drop(full);
    f.runtime.shutdown().await;
}
#[tokio::test(start_paused = true)]
async fn a_paused_shell_closes_only_after_the_screen_stops_making_progress() {
    let f = RaceFixture::agent().await;
    let id = only_session(&f);
    let reader = pause(&f.handle);
    settle_tasks().await;
    let almost = limits::UI_STALL - Duration::from_millis(1);
    for _ in 0..3 {
        advance(almost).await;
        settle_tasks().await;
        assert_eq!(f.handle.snapshot().await.state, State::AgentOwned);
        let chunk = f.handle.next_ui_chunk().await.unwrap();
        f.handle.ack_ui(chunk.seq).await.unwrap();
        settle_tasks().await;
    }
    advance(almost).await;
    settle_tasks().await;
    assert_eq!(close_reason(&f, id), None);
    let mut change = f.handle.subscribe();
    change.borrow_and_update();
    advance(Duration::from_millis(2)).await;
    // The driver closes it by itself; nothing else may be needed to notice.
    tokio::time::timeout(Duration::from_millis(1), change.changed())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(change.borrow().state, State::Closed);
    assert_eq!(close_reason(&f, id), Some(CloseReason::OutputOverload));
    assert_eq!(reader.await.unwrap(), Err(CoreError::SessionClosed));
    f.runtime.shutdown().await;
}
#[tokio::test(start_paused = true)]
async fn a_shell_below_the_threshold_never_stalls_out() {
    let f = RaceFixture::agent().await;
    f.handle.receive(vec![b'x'; CHUNK]).await.unwrap();
    advance(limits::UI_STALL * 10).await;
    settle_tasks().await;
    assert_eq!(f.handle.snapshot().await.state, State::AgentOwned);
    f.runtime.shutdown().await;
}
#[tokio::test(start_paused = true)]
async fn reclaim_and_close_do_not_wait_for_a_paused_reader() {
    let f = RaceFixture::agent().await;
    let reader = pause(&f.handle);
    settle_tasks().await;
    f.handle.reclaim().await.unwrap();
    assert_eq!(f.handle.snapshot().await.state, State::UserOwned);
    f.handle.close(CloseReason::User).await;
    settle_tasks().await;
    assert!(reader.is_finished());
    assert_eq!(f.audit.lock().unwrap().closes, 1);
    f.runtime.shutdown().await;
}
/// The SSH loop that writes input is the one that hands over output, so a write
/// can only finish while output is still being taken.
#[tokio::test(start_paused = true)]
async fn output_keeps_being_read_while_input_is_being_written_but_never_overflows() {
    let f = RaceFixture::agent().await;
    fill(&f.handle, CHUNK).await;
    let mut held = Box::pin(f.handle.receive(vec![b'x'; CHUNK]));
    for _ in 0..20 {
        assert!(poll_once(held.as_mut()).await.is_pending());
        tokio::task::yield_now().await;
    }
    f.handle.submit(f.call(1, b"\x03")).await.unwrap();
    f.wait_write_started().await;
    held.await.unwrap();
    let reader = pause(&f.handle);
    settle_tasks().await;
    assert!(!reader.is_finished(), "the hard limit was hit");
    assert_eq!(f.handle.snapshot().await.state, State::AgentOwned);
    f.complete_write(WriteResult::Delivered);
    settle_tasks().await;
    assert_eq!(f.handle.snapshot().await.state, State::AgentOwned);
    f.handle.close(CloseReason::User).await;
    reader.await.unwrap().unwrap_err();
    f.runtime.shutdown().await;
}
#[tokio::test(start_paused = true)]
async fn handoff_is_refused_until_the_backlog_has_arrived() {
    let f = RaceFixture::agent().await;
    f.handle.reclaim().await.unwrap();
    let stream = StreamId::from_u128(99);
    fill(&f.handle, CHUNK).await;
    let handle = f.handle.clone();
    let held = tokio::spawn(async move { handle.receive(vec![b'x'; CHUNK]).await });
    settle_tasks().await;
    let before = f.handle.snapshot().await;
    let refused = f.handle.handoff(f.connection, stream).await;
    assert_eq!(refused, Err(CoreError::OutputBacklog));
    assert_eq!(f.handle.snapshot().await, before);
    drain(&f.handle).await;
    held.await.unwrap().unwrap();
    // Reading goes on, but what the remote held back has yet to arrive.
    advance(limits::BACKLOG_SETTLE - Duration::from_millis(1)).await;
    let refused = f.handle.handoff(f.connection, stream).await;
    assert_eq!(refused, Err(CoreError::OutputBacklog));
    f.handle.receive(b"PRIVATE".to_vec()).await.unwrap();
    advance(Duration::from_millis(1)).await;
    f.handle.handoff(f.connection, stream).await.unwrap();
    f.handle.receive(b"PUBLIC".to_vec()).await.unwrap();
    assert_eq!(public_text(&f, stream).await, "PUBLIC");
    f.runtime.shutdown().await;
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);
impl Recorder for Log {
    fn session(&self, _: SessionId) -> Box<dyn SessionRecorder> {
        Box::new(self.clone())
    }
}
impl SessionRecorder for Log {
    fn started(&mut self, _: ConnectionId) {}
    fn output(&mut self, _: ConnectionId, _: u16, bytes: &[u8]) {
        self.0.lock().unwrap().extend(bytes);
    }
    fn input(&mut self, _: ConnectionId, _: RequestId, _: &[u8], _: InputOutcome) {}
    fn ended(&mut self, _: ConnectionId, _: ControlEnd) {}
}
/// Handoff can be accepted just before the flood and complete during it.
#[test]
fn a_backlog_that_starts_during_handoff_stays_out_of_the_agent_stream_and_log() {
    let (agent, stream) = (ConnectionId::from_u128(1), StreamId::from_u128(2));
    let id = SessionId::from_u128(3);
    let log = Log::default();
    let mut registry = Registry::new(AppId::from_u128(4));
    registry.set_recorder(Arc::new(log.clone()));
    registry.register_connection(agent).unwrap();
    let mut session = Session::new(id);
    session.connected().unwrap();
    registry.insert_session(session).unwrap();
    let s = registry.session_mut(id).unwrap();
    s.submit(InputCall {
        principal: Principal::User,
        epoch: s.snapshot().epoch,
        request_id: RequestId::from_u128(5),
        payload: b"cat private.log\r".to_vec(),
    })
    .unwrap();
    let op = s.start_write().unwrap();
    s.handoff(agent, stream, Duration::ZERO).unwrap();
    s.receive(&vec![b'x'; limits::UI_PAUSE]).unwrap();
    s.finish_write(op.id, WriteResult::Delivered).unwrap();
    assert_eq!(s.snapshot().state, State::AgentOwned);
    s.receive(b"PRIVATE-1").unwrap();
    while let Some(chunk) = s.next_ui_chunk() {
        s.ack_ui(chunk.seq).unwrap();
    }
    s.receive(b"PRIVATE-2").unwrap();
    s.tick(limits::BACKLOG_SETTLE);
    s.receive(b"PUBLIC").unwrap();
    let page = s
        .read(&ReadCall {
            connection: agent,
            epoch: s.snapshot().epoch,
            stream,
            cursor: SafeInt::new(0).unwrap(),
            limit: 100,
        })
        .unwrap();
    assert_eq!(page.text, "PUBLIC");
    assert_eq!(*log.0.lock().unwrap(), b"PUBLIC");
}
