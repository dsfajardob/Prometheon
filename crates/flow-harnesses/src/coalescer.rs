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

/// Maximum UTF-8 byte length of any single emitted [`CoalescedLogFrame`]. Bursts larger than
/// this are split on UTF-8 char boundaries without lowering the coalescing interval.
pub const MAX_COALESCED_FRAME_BYTES: usize = 64 * 1024;

/// Stateful streaming UTF-8 decoder holding 1–3 incomplete trailing code-point bytes across
/// flush boundaries so multi-byte characters are never corrupted into `\u{FFFD}`.
#[derive(Default)]
struct Utf8ChunkDecoder {
    pending: [u8; 3],
    pending_len: usize,
}

impl Utf8ChunkDecoder {
    fn push(&mut self, input: &[u8]) -> String {
        if input.is_empty() {
            return String::new();
        }
        let combined;
        let mut slice = if self.pending_len > 0 {
            let mut buf = Vec::with_capacity(self.pending_len + input.len());
            buf.extend_from_slice(&self.pending[..self.pending_len]);
            buf.extend_from_slice(input);
            self.pending_len = 0;
            combined = buf;
            combined.as_slice()
        } else {
            input
        };

        let mut out = String::with_capacity(slice.len());
        loop {
            match std::str::from_utf8(slice) {
                Ok(valid) => {
                    out.push_str(valid);
                    break;
                }
                Err(err) => {
                    let valid_len = err.valid_up_to();
                    if valid_len > 0
                        && let Some(prefix) = slice.get(..valid_len)
                        && let Ok(valid) = std::str::from_utf8(prefix)
                    {
                        out.push_str(valid);
                    }
                    let rest = slice.get(valid_len..).unwrap_or_default();
                    if let Some(invalid_len) = err.error_len() {
                        out.push('\u{FFFD}');
                        slice = rest.get(invalid_len..).unwrap_or_default();
                        if slice.is_empty() {
                            break;
                        }
                    } else {
                        let hold = rest.len().min(self.pending.len());
                        if let (Some(dst), Some(src)) =
                            (self.pending.get_mut(..hold), rest.get(..hold))
                        {
                            dst.copy_from_slice(src);
                            self.pending_len = hold;
                        }
                        break;
                    }
                }
            }
        }
        out
    }

    fn finish(&mut self) -> String {
        if self.pending_len > 0 {
            self.pending_len = 0;
            "\u{FFFD}".to_owned()
        } else {
            String::new()
        }
    }

    const fn has_pending(&self) -> bool {
        self.pending_len > 0
    }
}

/// Splits `text` into valid UTF-8 chunks of at most `max_bytes` bytes (minimum 1 char per chunk).
fn split_utf8_chunks(mut text: &str, max_bytes: usize) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let cap = max_bytes.max(4);
    let mut chunks = Vec::new();
    while !text.is_empty() {
        if text.len() <= cap {
            chunks.push(text.to_owned());
            break;
        }
        let mut split = cap;
        while split > 0 && !text.is_char_boundary(split) {
            split -= 1;
        }
        if split == 0 {
            split = text.chars().next().map_or(text.len(), char::len_utf8);
        }
        let (head, tail) = text.split_at(split);
        chunks.push(head.to_owned());
        text = tail;
    }
    chunks
}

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
    decoders: BTreeMap<(NodeId, StreamKey), (Utf8ChunkDecoder, u64)>,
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

    async fn send_chunked_text(
        tx: &mpsc::Sender<CoalescedLogFrame>,
        key: &(NodeId, StreamKey),
        text: &str,
        timestamp_unix_ms: u64,
    ) -> bool {
        for piece in split_utf8_chunks(text, MAX_COALESCED_FRAME_BYTES) {
            let frame = CoalescedLogFrame {
                node_id: key.0.clone(),
                stream: key.1.to_stream(),
                text: piece,
                timestamp_unix_ms,
            };
            if tx.send(frame).await.is_err() {
                return false;
            }
        }
        true
    }

    async fn flush_into(&mut self, tx: &mpsc::Sender<CoalescedLogFrame>, eof: bool) -> bool {
        let keys = std::mem::take(&mut self.order);
        for key in keys {
            if let Some(entry) = self.entries.remove(&key) {
                let (decoder, last_ts) = self.decoders.entry(key.clone()).or_default();
                *last_ts = entry.timestamp_unix_ms;
                let mut text = decoder.push(&entry.bytes);
                if eof {
                    text.push_str(&decoder.finish());
                }
                if !text.is_empty()
                    && !Self::send_chunked_text(tx, &key, &text, entry.timestamp_unix_ms).await
                {
                    self.entries.clear();
                    self.decoders.clear();
                    return false;
                }
            }
        }

        if eof {
            let remaining = std::mem::take(&mut self.decoders);
            for (key, (mut decoder, last_ts)) in remaining {
                if decoder.has_pending() {
                    let tail = decoder.finish();
                    if !tail.is_empty() && !Self::send_chunked_text(tx, &key, &tail, last_ts).await
                    {
                        self.entries.clear();
                        return false;
                    }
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
                    if !buffer.flush_into(&tx, false).await {
                        break;
                    }
                }
                maybe_chunk = rx.recv() => {
                    if let Some(chunk) = maybe_chunk {
                        buffer.push(chunk);
                    } else {
                        let _ = buffer.flush_into(&tx, true).await;
                        break;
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
    async fn coalesces_high_rate_burst_without_losing_bytes()
    -> Result<(), Box<dyn std::error::Error>> {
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

    #[tokio::test]
    async fn preserves_multibyte_utf8_split_one_byte_at_a_time_across_flushes()
    -> Result<(), Box<dyn std::error::Error>> {
        let sample = "héllo ─ 世界 🚀 ✓";
        let (frame_tx, mut frame_rx) = mpsc::channel::<CoalescedLogFrame>(64);
        let mut buffer = CoalesceBuffer::default();

        for (idx, &byte) in sample.as_bytes().iter().enumerate() {
            buffer.push(RawLogChunk {
                node_id: NodeId::from("utf8-node"),
                stream: LogStream::Stdout,
                bytes: vec![byte],
                timestamp_unix_ms: u64::try_from(idx).unwrap_or(0),
            });
            assert!(buffer.flush_into(&frame_tx, false).await);
        }
        assert!(buffer.flush_into(&frame_tx, true).await);
        drop(frame_tx);

        let mut combined = String::new();
        while let Some(frame) = frame_rx.recv().await {
            combined.push_str(&frame.text);
        }
        assert_eq!(combined, sample);
        assert!(!combined.contains('\u{FFFD}'));
        Ok(())
    }

    #[tokio::test]
    async fn flushes_invalid_and_truncated_utf8_as_replacement_on_eof()
    -> Result<(), Box<dyn std::error::Error>> {
        let (frame_tx, mut frame_rx) = mpsc::channel::<CoalescedLogFrame>(16);
        let mut buffer = CoalesceBuffer::default();
        // Valid "ok", invalid 0xFF, valid "!", then truncated 2-byte prefix of a 4-byte emoji.
        buffer.push(RawLogChunk {
            node_id: NodeId::from("bad-utf8"),
            stream: LogStream::Stderr,
            bytes: vec![b'o', b'k', 0xFF, b'!', 0xF0, 0x9F],
            timestamp_unix_ms: 1,
        });
        assert!(buffer.flush_into(&frame_tx, false).await);
        assert!(buffer.flush_into(&frame_tx, true).await);
        drop(frame_tx);

        let mut combined = String::new();
        while let Some(frame) = frame_rx.recv().await {
            combined.push_str(&frame.text);
        }
        assert_eq!(combined, "ok\u{FFFD}!\u{FFFD}");
        Ok(())
    }

    #[tokio::test]
    async fn caps_each_flushed_frame_at_64kib_on_utf8_boundaries()
    -> Result<(), Box<dyn std::error::Error>> {
        let (frame_tx, mut frame_rx) = mpsc::channel::<CoalescedLogFrame>(32);
        let mut buffer = CoalesceBuffer::default();
        // 3-byte UTF-8 character repeated so 64 KiB lands mid-character (65536 % 3 != 0).
        let huge = "─".repeat(40_000);
        buffer.push(RawLogChunk {
            node_id: NodeId::from("cap-node"),
            stream: LogStream::Stdout,
            bytes: huge.as_bytes().to_vec(),
            timestamp_unix_ms: 42,
        });
        assert!(buffer.flush_into(&frame_tx, true).await);
        drop(frame_tx);

        let mut frames = Vec::new();
        while let Some(frame) = frame_rx.recv().await {
            assert!(
                frame.text.len() <= MAX_COALESCED_FRAME_BYTES,
                "frame length {} exceeded cap {}",
                frame.text.len(),
                MAX_COALESCED_FRAME_BYTES
            );
            frames.push(frame.text);
        }
        assert!(frames.len() >= 2);
        assert_eq!(frames.concat(), huge);
        Ok(())
    }
}
