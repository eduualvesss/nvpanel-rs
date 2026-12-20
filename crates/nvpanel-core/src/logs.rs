//! Ring-buffer em memoria para logs recentes expostos via D-Bus (`GetRecentLogs`).

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_LOG_CAPACITY: usize = 200;

/// Buffer circular thread-safe contendo entradas `(unix_ms, categoria, mensagem)`.
pub struct LogRingBuffer {
    capacity: usize,
    entries: Mutex<VecDeque<(u64, String, String)>>,
}

impl Default for LogRingBuffer {
    fn default() -> Self {
        Self::new(DEFAULT_LOG_CAPACITY)
    }
}

impl LogRingBuffer {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            entries: Mutex::new(VecDeque::with_capacity(cap)),
        }
    }

    pub fn push(&self, category: &str, message: impl Into<String>) {
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0);
        let entry = (ts_ms, category.to_owned(), message.into());
        let mut guard = match self.entries.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if guard.len() >= self.capacity {
            let _ = guard.pop_front();
        }
        guard.push_back(entry);
    }

    pub fn snapshot(&self) -> Vec<(u64, String, String)> {
        let guard = match self.entries.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.iter().cloned().collect()
    }

    pub fn clear(&self) {
        let mut guard = match self.entries.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_enforces_capacity_fifo_order_and_clear() {
        let buf = LogRingBuffer::new(3);
        buf.push("IPC", "msg1");
        buf.push("NVML", "msg2");
        buf.push("Aviso", "msg3");
        buf.push("IPC", "msg4");

        let snap = buf.snapshot();
        assert_eq!(snap.len(), 3);
        assert_eq!(snap[0].1, "NVML");
        assert_eq!(snap[0].2, "msg2");
        assert_eq!(snap[1].1, "Aviso");
        assert_eq!(snap[1].2, "msg3");
        assert_eq!(snap[2].1, "IPC");
        assert_eq!(snap[2].2, "msg4");
        assert!(snap[0].0 <= snap[1].0 && snap[1].0 <= snap[2].0);

        buf.clear();
        assert!(buf.snapshot().is_empty());
    }
}
