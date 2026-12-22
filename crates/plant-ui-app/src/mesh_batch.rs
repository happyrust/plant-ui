//! Coalesce readers of the same content key, including readers arriving in flight.
use std::collections::{HashMap, HashSet};
#[derive(Debug, PartialEq)]
enum Frame {
    Found(std::ops::Range<usize>),
    Missing,
    ReadFailed,
    Deferred,
}

fn decode(bytes: &[u8], keys: &[String]) -> Option<HashMap<String, Frame>> {
    let (header, mut rest) = bytes.split_at_checked(8)?;
    let count = u32::from_le_bytes(header[4..].try_into().ok()?) as usize;
    if &header[..4] != b"PMB1" || count != keys.len() {
        return None;
    }
    let mut pending: HashSet<_> = keys.iter().map(String::as_str).collect();
    let mut found = HashMap::new();
    for _ in 0..count {
        let (frame, data) = rest.split_at_checked(8)?;
        let status = frame[0];
        let name_len = frame[1] as usize;
        let size = u32::from_le_bytes(frame[4..].try_into().ok()?) as usize;
        if status > 3 || frame[2..4] != [0, 0] || (status == 0) != (size > 0) {
            return None;
        }
        let (name, data) = data.split_at_checked(name_len.next_multiple_of(8))?;
        let key = std::str::from_utf8(&name[..name_len]).ok()?;
        if !pending.remove(key) {
            return None;
        }
        let (_, tail) = data.split_at_checked(size.checked_next_multiple_of(8)?)?;
        found.insert(
            key.to_owned(),
            match status {
                0 => {
                    let start = bytes.len() - data.len();
                    Frame::Found(start..start + size)
                }
                1 => Frame::Missing,
                2 => Frame::ReadFailed,
                _ => Frame::Deferred,
            },
        );
        rest = tail;
    }
    (rest.len() == 8 && &rest[..4] == b"PMBE" && rest[4..] == header[4..]).then_some(found)
}

fn eligible(assets: &str, base: &str, key: &str) -> bool {
    (assets == "assets/meshes" || assets == format!("{base}/assets/meshes"))
        && (1..=128).contains(&key.len())
        && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

fn retry_limit(n: usize) -> Option<usize> {
    (n > 8).then_some(n.div_ceil(2).max(8))
}
#[cfg(target_arch = "wasm32")]
pub(crate) use web::read;
#[cfg(target_arch = "wasm32")]
mod web {
    use super::{Frame, decode, retry_limit};
    use crate::model_update_api::{base_url, model_capabilities, post_bytes};
    use futures::{
        channel::oneshot,
        stream::{FuturesUnordered, StreamExt},
    };
    use plant_ui_view3d::mesh_source::{BatchResult, MeshBytes};
    use std::sync::Arc;
    use std::{
        cell::RefCell,
        collections::{HashMap, VecDeque},
        pin::Pin,
        time::Duration,
    };
    type Reply = oneshot::Sender<BatchResult>;
    type Source = (String, bool);
    #[derive(Default)]
    struct Queue {
        keys: VecDeque<String>,
        listeners: HashMap<String, Vec<Reply>>,
    }
    thread_local! {static PENDING:RefCell<HashMap<Source,Queue>>=RefCell::new(HashMap::new());}
    pub(crate) fn read(
        assets: &str,
        key: &str,
        lod: bool,
    ) -> Pin<Box<dyn Future<Output = BatchResult>>> {
        let base = base_url();
        let capabilities = model_capabilities(&base);
        let limit = capabilities.mesh_batch_max_keys.unwrap_or(0).min(128) as usize;
        if limit < 2
            || !super::eligible(assets, &base, key)
            || (lod && capabilities.mesh_batch_lod_version != Some(1))
        {
            return Box::pin(async { BatchResult::Fallback });
        }
        let source = (base, lod);
        let (tx, rx) = oneshot::channel();
        let first = PENDING.with_borrow_mut(|all| {
            let first = !all.contains_key(&source);
            let q = all.entry(source.clone()).or_default();
            let listeners = q.listeners.entry(key.to_owned()).or_default();
            if listeners.is_empty() {
                q.keys.push_back(key.to_owned());
            }
            listeners.push(tx);
            first
        });
        if first {
            wasm_bindgen_futures::spawn_local(flush(source, limit));
        }
        Box::pin(async move { rx.await.unwrap_or(BatchResult::Fallback) })
    }
    fn reply(source: &Source, key: &str, data: BatchResult) {
        let mut waiters = PENDING
            .with_borrow_mut(|all| all.get_mut(source).and_then(|q| q.listeners.remove(key)))
            .unwrap_or_default();
        if let Some(last) = waiters.pop() {
            for tx in waiters {
                let _ = tx.send(data.clone());
            }
            let _ = last.send(data);
        }
    }
    fn pop(source: &Source, limit: usize) -> Vec<String> {
        PENDING.with_borrow_mut(|all| {
            let mut keys = Vec::new();
            let mut bytes = 0u64;
            if let Some(q) = all.get_mut(source) {
                while let Some(k) = q.keys.front() {
                    let size = plant_ui_view3d::scene_hints::get(k).map_or(32 * 1024, |x| x.0);
                    if keys.len() >= limit
                        || (!keys.is_empty() && bytes.saturating_add(size) > 4 * 1024 * 1024)
                    {
                        break;
                    }
                    bytes = bytes.saturating_add(size);
                    keys.push(q.keys.pop_front().unwrap());
                }
            }
            keys
        })
    }
    struct Packet {
        data: Arc<Vec<u8>>,
        frames: HashMap<String, Frame>,
    }

    async fn request(
        source: &Source,
        keys: Vec<String>,
        tries: u8,
    ) -> (Vec<String>, u8, Option<Packet>) {
        let mut body = serde_json::json!({"keys":keys});
        if source.1 {
            body["lod"] = 1.into();
            body["lod_version"] = 1.into();
        }
        let frames = post_bytes(
            &source.0,
            "/api/v1/meshes/batch",
            body.to_string(),
            Duration::from_secs(5),
        )
        .await
        .ok()
        .and_then(|bytes| {
            let frames = decode(&bytes, &keys)?;
            Some(Packet {
                data: Arc::new(bytes),
                frames,
            })
        });
        (keys, tries, frames)
    }
    async fn flush(source: Source, limit: usize) {
        let mut running = FuturesUnordered::new();
        let mut retry = VecDeque::new();
        let mut lanes = 3usize;
        let mut wins = 0;
        loop {
            while running.len() < lanes {
                let (keys, tries) = retry
                    .pop_front()
                    .unwrap_or_else(|| (pop(&source, limit), 0));
                if keys.is_empty() {
                    break;
                }
                if keys.len() == 1 && tries == 0 {
                    reply(&source, &keys[0], BatchResult::Fallback);
                    continue;
                }
                running.push(request(&source, keys, tries));
            }
            let Some((keys, tries, mut frames)) = running.next().await else {
                PENDING.with_borrow_mut(|all| {
                    all.remove(&source);
                });
                return;
            };
            let mut again = Vec::new();
            if frames.is_none() {
                lanes = lanes.saturating_sub(1).max(1);
                wins = 0;
            } else {
                wins += 1;
                if wins >= 4 {
                    lanes = (lanes + 1).min(3);
                    wins = 0;
                }
            }
            for key in &keys {
                let value = frames.as_mut().and_then(|m| m.frames.remove(key));
                match value {
                    Some(Frame::Found(range)) => {
                        let packet = frames.as_ref().expect("数据帧属于当前响应");
                        reply(
                            &source,
                            key,
                            MeshBytes::shared(packet.data.clone(), range)
                                .map_or(BatchResult::Fallback, BatchResult::Found),
                        );
                    }
                    Some(Frame::Missing) => reply(&source, key, BatchResult::Missing),
                    Some(Frame::Deferred) if tries < 6 => again.push(key.clone()),
                    Some(Frame::ReadFailed) if tries < 2 => again.push(key.clone()),
                    None if tries < 5 && retry_limit(keys.len()).is_some() => {
                        again.push(key.clone())
                    }
                    _ => reply(&source, key, BatchResult::Fallback),
                }
            }
            let size = retry_limit(keys.len()).unwrap_or(8);
            for chunk in again.chunks(size) {
                retry.push_back((chunk.to_vec(), tries + 1));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(frames: &[(&str, u8, &[u8])]) -> Vec<u8> {
        let n = (frames.len() as u32).to_le_bytes();
        let mut bytes = b"PMB1".to_vec();
        bytes.extend(n);
        for &(name, status, payload) in frames {
            bytes.extend([status, name.len() as u8, 0, 0]);
            bytes.extend((payload.len() as u32).to_le_bytes());
            for field in [name.as_bytes(), payload] {
                bytes.extend(field);
                bytes.resize(bytes.len().next_multiple_of(8), 0);
            }
        }
        bytes.extend(b"PMBE");
        bytes.extend(n);
        bytes
    }

    #[test]
    fn mesh_batch_unordered_frames_and_individual_fallback() {
        let keys = ["a", "b", "c", "d", "e"].map(str::to_owned);
        let bytes = packet(&[
            ("d", 3, b""),
            ("b", 0, b"xyz"),
            ("c", 2, b""),
            ("a", 0, b"123456789"),
            ("e", 1, b""),
        ]);
        let decoded = decode(&bytes, &keys).unwrap();
        assert_eq!(decoded.len(), 5);
        assert_eq!(decoded["c"], Frame::ReadFailed);
        assert_eq!(decoded["e"], Frame::Missing);
        assert_eq!(decoded["d"], Frame::Deferred);
        assert_eq!(retry_limit(128), Some(64));
        assert_eq!(retry_limit(8), None);
        for (key, want) in [("a", b"123456789".as_slice()), ("b", b"xyz".as_slice())] {
            let Frame::Found(range) = &decoded[key] else {
                panic!("数据帧缺失")
            };
            assert_eq!(&bytes[range.clone()], want);
        }
        for end in 0..bytes.len() {
            assert!(decode(&bytes[..end], &keys).is_none());
        }
    }

    #[test]
    fn mesh_batch_refuses_duplicates_wrong_keys_and_invalid_frames() {
        let keys = ["a", "b"].map(str::to_owned);
        for second in ["a", "wrong"] {
            assert!(decode(&packet(&[("a", 0, b"1"), (second, 0, b"2")]), &keys).is_none());
        }
        let original = packet(&[("a", 0, b"1"), ("b", 0, b"2")]);
        for i in [0, 4, 8, 10, 15, original.len() - 8, original.len() - 1] {
            let mut bad = original.clone();
            bad[i] = 255;
            assert!(decode(&bad, &keys).is_none());
        }
    }

    #[test]
    fn mesh_batch_does_not_override_a_custom_asset_server() {
        let base = "https://model.test";
        assert!(eligible("assets/meshes", base, "ab_123"));
        assert!(eligible("https://model.test/assets/meshes", base, "ab_123"));
        assert!(!eligible("https://cdn.test/assets/meshes", base, "ab_123"));
        assert!(!eligible("assets/meshes", base, "../ab_123"));
    }

    #[test]
    fn payload_offsets_exclude_names_and_padding_even_when_reordered() {
        let keys = vec!["a".to_owned(), "long_key_12345".to_owned(), "b".to_owned()];
        let bytes = packet(&[
            ("b", 0, &[2; 17]),
            ("a", 0, &[9; 8]),
            ("long_key_12345", 0, &[3; 5]),
        ]);
        let decoded = decode(&bytes, &keys).unwrap();
        let mut spans = vec![];
        for (key, expected) in [
            ("a", &[9; 8][..]),
            ("b", &[2; 17][..]),
            ("long_key_12345", &[3; 5][..]),
        ] {
            let Frame::Found(range) = &decoded[key] else {
                panic!("缺数据帧")
            };
            assert_eq!(&bytes[range.clone()], expected);
            spans.push(range.clone());
        }
        spans.sort_by_key(|range| range.start);
        assert!(spans.windows(2).all(|w| w[0].end <= w[1].start));
    }
}
