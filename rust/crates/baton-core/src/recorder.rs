use crate::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputOutcome {
    Delivered,
    Uncertain,
    NotSent,
    /// The shell closed while the bytes were being written.
    UncertainClosed,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlEnd {
    Reclaimed,
    Closed(CloseReason),
}
/// Receives what an agent did while it controlled one shell. User-controlled
/// output and user input never reach it. Calls run under the registry lock, so
/// an implementation must not block, take application locks or re-enter the core.
pub trait SessionRecorder: Send {
    fn started(&mut self, owner: ConnectionId);
    fn output(&mut self, owner: ConnectionId, columns: u16, bytes: &[u8]);
    fn input(&mut self, owner: ConnectionId, id: RequestId, payload: &[u8], outcome: InputOutcome);
    fn ended(&mut self, owner: ConnectionId, end: ControlEnd);
}
pub trait Recorder: Send + Sync {
    fn session(&self, id: SessionId) -> Box<dyn SessionRecorder>;
}
