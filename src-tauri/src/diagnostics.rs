use serde::Serialize;
use std::{
    collections::VecDeque,
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_ERRORS: usize = 32;
const MAX_MESSAGE_CHARS: usize = 2048;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ErrorRecord {
    timestamp_ms: u128,
    message: String,
}

#[derive(Default)]
struct ErrorHistory(VecDeque<ErrorRecord>);

impl ErrorHistory {
    fn record(&mut self, message: &str) {
        let mut tail: Vec<_> = message.chars().rev().take(MAX_MESSAGE_CHARS).collect();
        tail.reverse();
        let message: String = tail.into_iter().collect();
        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        if let Some(last) = self.0.back_mut().filter(|last| last.message == message) {
            last.timestamp_ms = timestamp_ms;
            return;
        }
        if self.0.len() == MAX_ERRORS {
            self.0.pop_front();
        }
        self.0.push_back(ErrorRecord {
            timestamp_ms,
            message,
        });
    }
}

fn history() -> &'static Mutex<ErrorHistory> {
    static HISTORY: OnceLock<Mutex<ErrorHistory>> = OnceLock::new();
    HISTORY.get_or_init(|| Mutex::new(ErrorHistory::default()))
}

pub(crate) fn record_error(message: &str) {
    if let Ok(mut history) = history().lock() {
        history.record(message);
    }
}

pub(crate) fn recent_errors() -> Vec<ErrorRecord> {
    history()
        .lock()
        .map(|history| history.0.iter().cloned().collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_bounds_messages_and_coalesces_consecutive_errors() {
        let mut history = ErrorHistory::default();
        history.record("repetido");
        history.record("repetido");
        assert_eq!(history.0.len(), 1);
        for i in 0..MAX_ERRORS + 5 {
            history.record(&format!("error {i}"));
        }
        assert_eq!(history.0.len(), MAX_ERRORS);
        assert_eq!(history.0.front().unwrap().message, "error 5");
        history.record(&"á".repeat(4096));
        assert_eq!(
            history.0.back().unwrap().message.chars().count(),
            MAX_MESSAGE_CHARS
        );
    }
}
