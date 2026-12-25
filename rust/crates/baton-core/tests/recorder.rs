use baton_core::*;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
enum Event {
    Started,
    Output(u16, Vec<u8>),
    Input(u128, Vec<u8>, InputOutcome),
    Ended(ControlEnd),
}
use Event::*;
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<Event>>>);
impl Log {
    fn push(&self, owner: ConnectionId, event: Event) {
        assert_eq!(owner, AGENT);
        self.0.lock().unwrap().push(event);
    }
    fn events(&self) -> Vec<Event> {
        self.0.lock().unwrap().clone()
    }
}
impl SessionRecorder for Log {
    fn started(&mut self, owner: ConnectionId) {
        self.push(owner, Started);
    }
    fn output(&mut self, owner: ConnectionId, columns: u16, bytes: &[u8]) {
        self.push(owner, Output(columns, bytes.to_vec()));
    }
    fn input(&mut self, owner: ConnectionId, id: RequestId, bytes: &[u8], outcome: InputOutcome) {
        self.push(owner, Input(id.as_u128(), bytes.to_vec(), outcome));
    }
    fn ended(&mut self, owner: ConnectionId, end: ControlEnd) {
        self.push(owner, Ended(end));
    }
}
impl Recorder for Log {
    fn session(&self, id: SessionId) -> Box<dyn SessionRecorder> {
        assert_eq!(id, SHELL);
        Box::new(self.clone())
    }
}
const AGENT: ConnectionId = ConnectionId::from_u128(2);
const SHELL: SessionId = SessionId::from_u128(1);
struct Fixture {
    registry: Registry,
    log: Log,
}
impl Fixture {
    fn user() -> Self {
        let log = Log::default();
        let mut registry = Registry::new(AppId::from_u128(9));
        registry.set_recorder(Arc::new(log.clone()));
        registry.insert_session(Session::new(SHELL)).unwrap();
        let mut f = Self { registry, log };
        f.shell().connected().unwrap();
        f
    }
    fn agent() -> Self {
        let mut f = Self::user();
        f.handoff();
        f
    }
    fn shell(&mut self) -> &mut Session {
        self.registry.session_mut(SHELL).unwrap()
    }
    fn handoff(&mut self) {
        self.shell()
            .handoff(AGENT, StreamId::from_u128(3), Duration::ZERO)
            .unwrap();
    }
    fn submit(&mut self, id: u128, bytes: &[u8]) {
        let epoch = self.shell().snapshot().epoch;
        self.shell()
            .submit(InputCall {
                principal: Principal::Agent(AGENT),
                epoch,
                request_id: RequestId::from_u128(id),
                payload: bytes.to_vec(),
            })
            .unwrap();
    }
}
#[test]
fn user_output_and_user_input_are_never_recorded() {
    let mut f = Fixture::user();
    let binding = f.shell().bind_view(ViewId::from_u128(7)).unwrap();
    let epoch = f.shell().snapshot().epoch;
    f.shell().receive(b"private").unwrap();
    f.shell()
        .submit_user_action(binding, epoch, SafeInt::new(1).unwrap(), b"pw".to_vec())
        .unwrap();
    let op = f.shell().start_write().unwrap();
    f.shell()
        .finish_write(op.id, WriteResult::Delivered)
        .unwrap();
    f.shell()
        .submit_user_action(binding, epoch, SafeInt::new(2).unwrap(), b"pw".to_vec())
        .unwrap();
    f.shell().start_write().unwrap();
    f.shell().close(CloseReason::User);
    assert_eq!(f.log.events(), vec![]);
}
#[test]
fn agent_segment_records_output_with_the_same_boundary_as_public_output() {
    let mut f = Fixture::user();
    f.shell().receive(b"before").unwrap();
    f.handoff();
    f.shell().receive(b"agent").unwrap();
    f.shell().reclaim(Duration::ZERO).unwrap();
    f.shell().receive(b"after").unwrap();
    assert_eq!(
        f.log.events(),
        vec![
            Started,
            Output(120, b"agent".to_vec()),
            Ended(ControlEnd::Reclaimed)
        ]
    );
}
#[test]
fn each_input_outcome_is_recorded_once() {
    let mut f = Fixture::agent();
    f.submit(1, b"one");
    let op = f.shell().start_write().unwrap();
    f.shell()
        .finish_write(op.id, WriteResult::Delivered)
        .unwrap();
    f.submit(2, b"two");
    let op = f.shell().start_write().unwrap();
    f.shell()
        .finish_write(op.id, WriteResult::Uncertain)
        .unwrap();
    f.submit(3, b"three");
    let epoch = f.shell().snapshot().epoch;
    for id in [3, 3, 1] {
        f.shell()
            .cancel_input(Principal::Agent(AGENT), epoch, RequestId::from_u128(id))
            .unwrap();
    }
    f.submit(1, b"one");
    f.submit(3, b"three");
    assert_eq!(
        f.log.events(),
        vec![
            Started,
            Input(1, b"one".to_vec(), InputOutcome::Delivered),
            Input(2, b"two".to_vec(), InputOutcome::Uncertain),
            Input(3, b"three".to_vec(), InputOutcome::NotSent),
        ]
    );
}
#[test]
fn reclaim_during_a_write_records_the_result_before_the_end() {
    let mut f = Fixture::agent();
    f.submit(1, b"one");
    f.submit(2, b"two");
    let op = f.shell().start_write().unwrap();
    f.shell().reclaim(Duration::ZERO).unwrap();
    f.shell().receive(b"during").unwrap();
    f.shell()
        .finish_write(op.id, WriteResult::Delivered)
        .unwrap();
    assert_eq!(
        f.log.events(),
        vec![
            Started,
            Input(2, b"two".to_vec(), InputOutcome::NotSent),
            Input(1, b"one".to_vec(), InputOutcome::Delivered),
            Ended(ControlEnd::Reclaimed),
        ]
    );
}
#[test]
fn close_during_a_write_records_unknown_then_the_reason() {
    for reclaiming in [false, true] {
        let mut f = Fixture::agent();
        f.submit(1, b"one");
        f.shell().start_write().unwrap();
        if !reclaiming {
            f.submit(2, b"two");
        } else {
            f.shell().reclaim(Duration::ZERO).unwrap();
        }
        f.shell().close(CloseReason::TransportLost);
        f.shell().close(CloseReason::User);
        let mut expected = vec![
            Started,
            Input(1, b"one".to_vec(), InputOutcome::UncertainClosed),
        ];
        if !reclaiming {
            expected.push(Input(2, b"two".to_vec(), InputOutcome::NotSent));
        }
        expected.push(Ended(ControlEnd::Closed(CloseReason::TransportLost)));
        assert_eq!(f.log.events(), expected);
    }
}
#[test]
fn last_chunk_before_output_overload_is_recorded() {
    let mut f = Fixture::agent();
    f.shell().receive(&vec![b'x'; limits::UI_BYTES]).unwrap();
    f.shell().receive(b"last").unwrap_err();
    assert_eq!(
        f.log.events()[2..],
        [
            Output(120, b"last".to_vec()),
            Ended(ControlEnd::Closed(CloseReason::OutputOverload))
        ]
    );
}
#[test]
fn intervention_requests_are_not_recorded_as_input() {
    let mut f = Fixture::agent();
    let epoch = f.shell().snapshot().epoch;
    f.shell()
        .request_user_control(AGENT, epoch, RequestId::from_u128(1), "help".into())
        .unwrap();
    f.shell().close(CloseReason::User);
    assert_eq!(
        f.log.events(),
        vec![Started, Ended(ControlEnd::Closed(CloseReason::User))]
    );
}
