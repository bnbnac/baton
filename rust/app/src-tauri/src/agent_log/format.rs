use baton_core::{CloseReason, ConnectionId, ControlEnd, InputOutcome, RequestId, SessionId};
#[derive(Clone, Copy, Debug)]
pub(crate) struct LocalTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub offset_minutes: i32,
}
#[derive(Clone, Debug)]
pub(crate) struct ShellMeta {
    pub label: String,
    pub host: String,
    pub port: u16,
    pub username: String,
}
impl LocalTime {
    #[cfg(windows)]
    pub fn now() -> Self {
        use windows_sys::Win32::System::{SystemInformation::GetLocalTime, Time::*};
        const DAYLIGHT: u32 = 2;
        let (time, bias) = unsafe {
            let mut time = std::mem::zeroed();
            GetLocalTime(&mut time);
            let mut zone = std::mem::zeroed();
            let season = GetTimeZoneInformation(&mut zone);
            let extra = if season == DAYLIGHT {
                zone.DaylightBias
            } else {
                zone.StandardBias
            };
            (time, zone.Bias + extra)
        };
        Self {
            year: time.wYear,
            month: time.wMonth as u8,
            day: time.wDay as u8,
            hour: time.wHour as u8,
            minute: time.wMinute as u8,
            second: time.wSecond as u8,
            offset_minutes: -bias,
        }
    }
    // Files are only created on Windows, so this time is never written.
    #[cfg(not(windows))]
    pub fn now() -> Self {
        Self {
            year: 1970,
            month: 1,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
            offset_minutes: 0,
        }
    }
    fn clock(&self) -> String {
        format!("{:02}:{:02}:{:02}", self.hour, self.minute, self.second)
    }
    fn date(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}
/// Characters that could start a new line or reorder the text around them.
pub(crate) fn is_deceptive(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}
fn clean(text: &str) -> String {
    text.chars().filter(|c| !is_deceptive(*c)).collect()
}
fn shell_id(id: SessionId) -> String {
    format!("{:032x}", id.as_u128())[..12].into()
}
fn short(id: u128) -> String {
    format!("{id:032x}")[..6].into()
}
fn shell_name(meta: &ShellMeta) -> &str {
    if meta.label.is_empty() {
        &meta.host
    } else {
        &meta.label
    }
}
pub(crate) fn file_name(t: &LocalTime, meta: &ShellMeta, id: SessionId, part: u32) -> String {
    let safe = |text: &str| -> String {
        text.chars()
            .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
            .take(32)
            .collect()
    };
    let mut name = safe(&meta.label);
    if name.is_empty() {
        name = safe(&meta.host.replace('.', "-"));
    }
    if name.is_empty() {
        name = "shell".into();
    }
    let suffix = if part > 1 {
        format!("_{part}")
    } else {
        String::new()
    };
    format!(
        "{}_{:02}{:02}{:02}_{name}_{}{suffix}.log",
        t.date(),
        t.hour,
        t.minute,
        t.second,
        shell_id(id)
    )
}
/// Whether `name` has the form `file_name` produces; cleanup touches nothing else.
pub(crate) fn is_log_name(name: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let is_id = |s: &str| s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit());
    let Some((stamp, rest)) = name
        .strip_suffix(".log")
        .and_then(|n| n.split_at_checked(17))
    else {
        return false;
    };
    let stamp_ok = stamp.bytes().enumerate().all(|(at, b)| match at {
        4 | 7 => b == b'-',
        10 => b == b'_',
        _ => b.is_ascii_digit(),
    });
    let named = |s: &str| {
        s.rsplit_once('_')
            .is_some_and(|(name, id)| name.len() > 1 && is_id(id))
    };
    stamp_ok
        && rest.starts_with('_')
        && (named(rest)
            || rest
                .rsplit_once('_')
                .is_some_and(|(head, part)| digits(part) && named(head)))
}
pub(crate) fn header(t: &LocalTime, meta: &ShellMeta, id: SessionId) -> String {
    let offset = t.offset_minutes.unsigned_abs();
    format!(
        "# Baton 에이전트 작업 기록 · {} ({}@{}:{}) · 셸 {} · UTC{}{:02}:{:02}",
        clean(shell_name(meta)),
        clean(&meta.username),
        clean(&meta.host),
        meta.port,
        shell_id(id),
        if t.offset_minutes < 0 { '-' } else { '+' },
        offset / 60,
        offset % 60
    )
}
fn mark(t: &LocalTime, text: &str) -> String {
    format!("=== {} {} {text}", t.date(), t.clock())
}
fn owner_text(name: Option<&str>, owner: ConnectionId) -> String {
    let id = short(owner.as_u128());
    match name {
        Some(name) => format!("Claude 세션 \"{}\" {id}", clean(name)),
        None => format!("Claude 세션 {id}"),
    }
}
pub(crate) fn started(t: &LocalTime, name: Option<&str>, owner: ConnectionId) -> String {
    mark(
        t,
        &format!("에이전트 제어 시작 · {}", owner_text(name, owner)),
    )
}
/// Logging began while the agent already had the shell.
pub(crate) fn joined(t: &LocalTime, name: Option<&str>, owner: ConnectionId) -> String {
    mark(
        t,
        &format!("에이전트 제어 중 · 기록 시작 · {}", owner_text(name, owner)),
    )
}
pub(crate) fn disabled(t: &LocalTime) -> String {
    mark(t, "기록 끔")
}
pub(crate) fn gap(t: &LocalTime) -> String {
    mark(t, "[기록 누락] 저장이 밀려 일부 내용이 빠졌습니다")
}
pub(crate) fn input(t: &LocalTime, id: RequestId, payload: &[u8], outcome: InputOutcome) -> String {
    let mut text = String::new();
    for c in String::from_utf8_lossy(payload).chars() {
        match c {
            '\r' => text.push_str("<Enter>"),
            '\n' => text.push_str("<LF>"),
            '\t' => text.push_str("<Tab>"),
            '\x7f' => text.push_str("<Backspace>"),
            '\x01'..='\x1a' => {
                text.push_str(&format!("<Ctrl+{}>", char::from(c as u8 + b'@')));
            }
            c if is_deceptive(c) => {
                text.push_str(&format!("<0x{:02x}>", u32::from(c)));
            }
            c => text.push(c),
        }
    }
    let outcome = match outcome {
        InputOutcome::Delivered => "전달됨",
        InputOutcome::Uncertain => "전달 여부 모름",
        InputOutcome::NotSent => "보내지 않음",
        InputOutcome::UncertainClosed => "전달 여부 모름(셸 종료)",
    };
    format!(
        "{} [입력 {}] {text} → {outcome}",
        t.clock(),
        short(id.as_u128())
    )
}
pub(crate) fn ended(t: &LocalTime, end: ControlEnd) -> String {
    let reason = match end {
        ControlEnd::Reclaimed => "사용자가 회수",
        ControlEnd::Closed(reason) => match reason {
            CloseReason::User => "사용자가 연결 종료",
            CloseReason::RemoteClosed => "서버가 종료",
            CloseReason::TransportLost | CloseReason::ConnectionLost => "연결 끊김",
            CloseReason::AppExit => "Baton 종료",
            CloseReason::TransitionTimeout => "제어권 전환 시간 초과",
            CloseReason::OutputOverload => "출력이 너무 많음",
            CloseReason::FrontendLost => "화면 연결 끊김",
            CloseReason::CounterExhausted => "내부 한도 초과",
        },
    };
    mark(t, &format!("에이전트 제어 끝 · {reason}"))
}
#[cfg(test)]
mod tests {
    use super::*;
    const T: LocalTime = LocalTime {
        year: 2026,
        month: 12,
        day: 25,
        hour: 14,
        minute: 2,
        second: 11,
        offset_minutes: 540,
    };
    const SHELL: SessionId = SessionId::from_u128(0x12130654ada3_00000000000000000000);
    const OWNER: ConnectionId = ConnectionId::from_u128(0x3f39e1c4_000000000000000000000000);
    fn meta(label: &str) -> ShellMeta {
        ShellMeta {
            label: label.into(),
            host: "192.0.2.10".into(),
            port: 22,
            username: "user".into(),
        }
    }
    #[test]
    fn records_match_the_design_example() {
        assert_eq!(
            header(&T, &meta("web1"), SHELL),
            "# Baton 에이전트 작업 기록 · web1 (user@192.0.2.10:22) · 셸 12130654ada3 · UTC+09:00"
        );
        assert_eq!(
            started(&T, Some("이슈 정리"), OWNER),
            "=== 2026-12-25 14:02:11 에이전트 제어 시작 · Claude 세션 \"이슈 정리\" 3f39e1"
        );
        assert_eq!(
            joined(&T, None, OWNER),
            "=== 2026-12-25 14:02:11 에이전트 제어 중 · 기록 시작 · Claude 세션 3f39e1"
        );
        let id = RequestId::from_u128(0xa81c03 << 104);
        assert_eq!(
            input(&T, id, b"docker compose ps", InputOutcome::Delivered),
            "14:02:11 [입력 a81c03] docker compose ps → 전달됨"
        );
        assert_eq!(
            ended(&T, ControlEnd::Reclaimed),
            "=== 2026-12-25 14:02:11 에이전트 제어 끝 · 사용자가 회수"
        );
        assert_eq!(
            ended(&T, ControlEnd::Closed(CloseReason::TransportLost)),
            "=== 2026-12-25 14:02:11 에이전트 제어 끝 · 연결 끊김"
        );
    }
    #[test]
    fn negative_offsets_keep_their_sign() {
        let t = LocalTime {
            offset_minutes: -210,
            ..T
        };
        assert!(header(&t, &meta("a"), SHELL).ends_with("UTC-03:30"));
    }
    #[test]
    fn outcomes_say_what_is_known() {
        for (outcome, text) in [
            (InputOutcome::Delivered, "→ 전달됨"),
            (InputOutcome::Uncertain, "→ 전달 여부 모름"),
            (InputOutcome::NotSent, "→ 보내지 않음"),
            (InputOutcome::UncertainClosed, "→ 전달 여부 모름(셸 종료)"),
        ] {
            assert!(input(&T, RequestId::from_u128(1), b"x", outcome).ends_with(text));
        }
    }
    #[test]
    fn payload_controls_are_visible() {
        let line = input(
            &T,
            RequestId::from_u128(1),
            b"a\nb\x03\x1b\t\x7f\r",
            InputOutcome::Delivered,
        );
        assert!(
            line.contains("] a<LF>b<Ctrl+C><0x1b><Tab><Backspace><Enter> →"),
            "{line}"
        );
    }
    #[test]
    fn names_cannot_forge_records() {
        let evil = "x\r\n=== 가짜\u{2028}\u{202e}";
        for line in [
            header(&T, &meta(evil), SHELL),
            started(&T, Some(evil), OWNER),
        ] {
            assert!(
                !line.contains(['\r', '\n', '\u{2028}', '\u{202e}']),
                "{line}"
            );
            assert!(line.contains("x=== 가짜"));
        }
    }
    #[test]
    fn file_name_is_safe() {
        assert_eq!(
            file_name(&T, &meta("web1"), SHELL, 1),
            "2026-12-25_140211_web1_12130654ada3.log"
        );
        assert_eq!(
            file_name(&T, &meta("web1"), SHELL, 2),
            "2026-12-25_140211_web1_12130654ada3_2.log"
        );
        assert_eq!(
            file_name(&T, &meta("..\\a/b:서버 1"), SHELL, 1),
            "2026-12-25_140211_ab서버1_12130654ada3.log"
        );
        assert!(file_name(&T, &meta(""), SHELL, 1).contains("_192-0-2-10_"));
        let mut nameless = meta("///");
        nameless.host = "::".into();
        assert!(file_name(&T, &nameless, SHELL, 1).contains("_shell_"));
        let long = file_name(&T, &meta(&"가".repeat(200)), SHELL, 1);
        assert_eq!(long.matches('가').count(), 32);
    }
    #[test]
    fn only_our_own_names_are_recognised() {
        for label in ["web1", "a_b-c", "서버", ""] {
            for part in [1, 2, 13] {
                let name = file_name(&T, &meta(label), SHELL, part);
                assert!(is_log_name(&name), "{name}");
            }
        }
        for name in [
            "notes.log",
            "2026-12-25.log",
            "2026-12-25_140211_12130654ada3.log",
            "2026-12-25_140211_web1_12130654ada3.log.bak",
            "2026-12-25_140211_web1_12130654ada3_x.log",
            "20가6-12-25_140211_web1_12130654ada3.log",
        ] {
            assert!(!is_log_name(name), "{name}");
        }
    }
}
