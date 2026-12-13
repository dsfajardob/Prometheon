use std::{collections::BTreeMap, time::Duration};

use flow_contracts::{LogStream, NodeId, RawLogChunk};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::mpsc,
    task::JoinHandle,
    time::{Instant, MissedTickBehavior},
};

/// Default log coalescing interval (~30 Hz ceiling).
pub const LOG_COALESCE_INTERVAL_MS: u64 = 33;

/// A rate-limited, coalesced log frame ready to be emitted over WebSocket / event sinks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoalescedLogFrame {
    pub node_id: NodeId,
    pub stream: LogStream,
    pub text: String,
    pub timestamp_unix_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum StreamKey {
    Stdout,
    Stderr,
    System,
}

impl StreamKey {
    const fn from_stream(stream: LogStream) -> Self {
        match stream {
            LogStream::Stdout => Self::Stdout,
            LogStream::Stderr => Self::Stderr,
            LogStream::System => Self::System,
        }
    }

    const fn to_stream(self) -> LogStream {
        match self {
            Self::Stdout => LogStream::Stdout,
            Self::Stderr => LogStream::Stderr,
            Self::System => LogStream::System,
        }
    }
}

struct BufferedStream {
    bytes: Vec<u8>,
    timestamp_unix_ms: u64,
}

#[derive(Default)]
struct CoalesceBuffer {
    order: Vec<(NodeId, StreamKey)>,
    entries: BTreeMap<(NodeId, StreamKey), BufferedStream>,
}

impl CoalesceBuffer {
    fn push(&mut self, chunk: RawLogChunk) {
        if chunk.bytes.is_empty() {
            return;
        }

        let key = (chunk.node_id, StreamKey::from_stream(chunk.stream));
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.bytes.extend_from_slice(&chunk.bytes);
            entry.timestamp_unix_ms = chunk.timestamp_unix_ms;
        } else {
            self.order.push(key.clone());
            self.entries.insert(
                key,
                BufferedStream {
                    bytes: chunk.bytes,
                    timestamp_unix_ms: chunk.timestamp_unix_ms,
                },
            );
        }
    }

    async fn flush_into(&mut self, tx: &mpsc::Sender<CoalescedLogFrame>) -> bool {
        if self.order.is_empty() {
            return true;
        }

        let keys = std::mem::take(&mut self.order);
        for key in keys {
            if let Some(entry) = self.entries.remove(&key) {
                let frame = CoalescedLogFrame {
                    node_id: key.0,
                    stream: key.1.to_stream(),
                    text: String::from_utf8_lossy(&entry.bytes).into_owned(),
                    timestamp_unix_ms: entry.timestamp_unix_ms,
                };
                if tx.send(frame).await.is_err() {
                    self.entries.clear();
                    return false;
                }
            }
        }
        true
    }
}

/// Spawns a background task that coalesces [`RawLogChunk`]s per `(node_id, stream)` and flushes
/// at most once every `interval_ms` milliseconds (default [`LOG_COALESCE_INTERVAL_MS`]), plus a
/// guaranteed final flush when `rx` closes so zero log bytes are ever lost.
#[must_use]
pub fn spawn_log_coalescer(
    mut rx: mpsc::Receiver<RawLogChunk>,
    tx: mpsc::Sender<CoalescedLogFrame>,
    interval_ms: u64,
) -> JoinHandle<()> {
    let period = Duration::from_millis(interval_ms.max(1));

    tokio::spawn(async move {
        let mut ticker = tokio::time::interval_at(Instant::now() + period, period);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut buffer = CoalesceBuffer::default();

        loop {
            tokio::select! {
                biased;
                _ = ticker.tick() => {
                    if !buffer.flush_into(&tx).await {
                        break;
                    }
                }
                maybe_chunk = rx.recv() => {
                    match maybe_chunk {
                        Some(chunk) => buffer.push(chunk),
                        None => {
                            let _ = buffer.flush_into(&tx).await;
                            break;
                        }
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn coalesces_high_rate_burst_without_losing_bytes() -> Result<(), Box<dyn std::error::Error>>
    {
        let (raw_tx, raw_rx) = mpsc::channel::<RawLogChunk>(256);
        let (frame_tx, mut frame_rx) = mpsc::channel::<CoalescedLogFrame>(64);

        let handle = spawn_log_coalescer(raw_rx, frame_tx, LOG_COALESCE_INTERVAL_MS);

        let mut expected = String::new();
        for idx in 0_u32..100 {
            let line = format!("burst-line-{idx}\n");
            expected.push_str(&line);
            raw_tx
                .send(RawLogChunk {
                    node_id: NodeId::from("node-burst"),
                    stream: LogStream::Stdout,
                    bytes: line.into_bytes(),
                    timestamp_unix_ms: 1_700_000_000_000 + u64::from(idx),
                })
                .await?;
        }

        // Keep the sender open across one coalescing interval to prove periodic 30 Hz flushing
        // fires on its own before channel closure, then send one final trailing chunk.
        let mut frames = Vec::new();
        let first_frame = tokio::time::timeout(Duration::from_millis(250), frame_rx.recv())
            .await?
            .ok_or("expected periodic coalesced frame before channel close")?;
        frames.push(first_frame);

        let tail = "burst-line-final\n";
        expected.push_str(tail);
        raw_tx
            .send(RawLogChunk {
                node_id: NodeId::from("node-burst"),
                stream: LogStream::Stdout,
                bytes: tail.as_bytes().to_vec(),
                timestamp_unix_ms: 1_700_000_000_999,
            })
            .await?;
        drop(raw_tx);

        while let Some(frame) = frame_rx.recv().await {
            frames.push(frame);
        }
        handle.await?;

        assert!(
            !frames.is_empty() && frames.len() <= 4,
            "expected 100+ rapid chunks to coalesce into <= 4 frames, got {}",
            frames.len()
        );

        let combined: String = frames.iter().map(|frame| frame.text.as_str()).collect();
        assert_eq!(combined, expected);
        assert!(frames.iter().all(|frame| {
            frame.node_id == NodeId::from("node-burst") && frame.stream == LogStream::Stdout
        }));

        Ok(())
    }

    #[tokio::test]
    async fn separates_streams_and_nodes_cleanly() -> Result<(), Box<dyn std::error::Error>> {
        let (raw_tx, raw_rx) = mpsc::channel::<RawLogChunk>(32);
        let (frame_tx, mut frame_rx) = mpsc::channel::<CoalescedLogFrame>(32);

        let handle = spawn_log_coalescer(raw_rx, frame_tx, LOG_COALESCE_INTERVAL_MS);

        raw_tx
            .send(RawLogChunk {
                node_id: NodeId::from("a"),
                stream: LogStream::Stdout,
                bytes: b"out-1 ".to_vec(),
                timestamp_unix_ms: 10,
            })
            .await?;
        raw_tx
            .send(RawLogChunk {
                node_id: NodeId::from("a"),
                stream: LogStream::Stderr,
                bytes: b"err-1 ".to_vec(),
                timestamp_unix_ms: 11,
            })
            .await?;
        raw_tx
            .send(RawLogChunk {
                node_id: NodeId::from("a"),
                stream: LogStream::Stdout,
                bytes: b"out-2".to_vec(),
                timestamp_unix_ms: 12,
            })
            .await?;
        drop(raw_tx);

        let mut stdout_text = String::new();
        let mut stderr_text = String::new();
        while let Some(frame) = frame_rx.recv().await {
            match frame.stream {
                LogStream::Stdout => stdout_text.push_str(&frame.text),
                LogStream::Stderr => stderr_text.push_str(&frame.text),
                LogStream::System => {}
            }
        }
        handle.await?;

        assert_eq!(stdout_text, "out-1 out-2");
        assert_eq!(stderr_text, "err-1 ");
        Ok(())
    }
}
