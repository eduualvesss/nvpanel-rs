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

    #[test]
    fn zero_capacity_keeps_only_the_latest_entry() {
        let buf = LogRingBuffer::new(0);
        buf.push("IPC", "first");
        buf.push("NVML", "second");

        let snap = buf.snapshot();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].1, "NVML");
        assert_eq!(snap[0].2, "second");
    }

    #[test]
    fn default_buffer_retains_the_latest_entries_in_order() {
        let buf = LogRingBuffer::default();
        for n in 0..2 * DEFAULT_LOG_CAPACITY {
            buf.push("IPC", n.to_string());
        }

        let snap = buf.snapshot();
        assert_eq!(snap.len(), DEFAULT_LOG_CAPACITY);
        for (i, (_, _, message)) in snap.iter().enumerate() {
            assert_eq!(message, &(DEFAULT_LOG_CAPACITY + i).to_string());
        }
    }

    #[test]
    fn concurrent_snapshots_stay_bounded_and_ordered_across_clears() {
        use std::sync::Barrier;
        use std::thread;

        const CAPACITY: usize = 8;
        const WRITES: usize = 256;
        let buf = LogRingBuffer::new(CAPACITY);
        let phase = Barrier::new(3);
        let write = |category| {
            buf.push(category, "before clear");
            phase.wait();
            phase.wait();
            for n in 0..WRITES {
                buf.push(category, n.to_string());
                let snap = buf.snapshot();
                assert!(snap.len() <= CAPACITY);

                // Eviction and clear can remove a prefix, but cannot reorder
                // or leave gaps in one writer's remaining sequence.
                let mut last = std::collections::HashMap::new();
                for (_, source, message) in snap {
                    assert!(matches!(source.as_str(), "IPC" | "NVML"));
                    let seq = message.parse::<usize>().unwrap();
                    assert!(seq < WRITES);
                    if let Some(prev) = last.insert(source, seq) {
                        assert_eq!(seq, prev + 1);
                    }
                }
            }
        };

        thread::scope(|scope| {
            scope.spawn(|| write("IPC"));
            scope.spawn(|| write("NVML"));
            // Guarantee a clear between writes even if one thread runs far ahead.
            phase.wait();
            buf.clear();
            let cleared = buf.snapshot();
            phase.wait();
            assert!(cleared.is_empty());

            for _ in 0..64 {
                buf.clear();
                thread::yield_now();
            }
        });

        buf.clear();
        buf.push("IPC", "after");
        let snap = buf.snapshot();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].2, "after");
    }

    #[test]
    fn poisoned_lock_still_allows_snapshot_push_and_clear() {
        let buf = LogRingBuffer::new(1);
        buf.push("IPC", "before");
        let result = std::panic::catch_unwind(|| {
            let _guard = buf.entries.lock().unwrap();
            panic!("simulate a writer failing while holding the lock");
        });
        assert!(result.is_err());
        assert!(buf.entries.is_poisoned());

        assert_eq!(buf.snapshot()[0].2, "before");
        buf.push("NVML", "after");
        assert_eq!(buf.snapshot()[0].2, "after");
        buf.clear();
        assert!(buf.snapshot().is_empty());
    }
}
