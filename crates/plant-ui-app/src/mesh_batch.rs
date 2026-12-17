//! 按浏览器同一轮的实际资产缺页合并请求。缓存命中的文件不进入队列，
//! 批量流缺项、超时或损坏时由原来的单文件读取器处理重试和错误提示。
use std::collections::{HashMap, HashSet};

fn decode(bytes: &[u8], keys: &[String]) -> Option<HashMap<String, Vec<u8>>> {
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
        let name_len = usize::from(frame[1]);
        let size = u32::from_le_bytes(frame[4..].try_into().ok()?) as usize;
        if status > 3 || frame[2..4] != [0, 0] || (status == 0) != (size > 0) {
            return None;
        }
        let (name, data) = data.split_at_checked(name_len.next_multiple_of(8))?;
        let key = std::str::from_utf8(&name[..name_len]).ok()?;
        if !pending.remove(key) {
            return None;
        }
        let (payload, tail) = data.split_at_checked(size.checked_next_multiple_of(8)?)?;
        if status == 0 {
            found.insert(key.to_owned(), payload[..size].to_vec());
        }
        rest = tail;
    }
    (rest.len() == 8 && &rest[..4] == b"PMBE" && rest[4..] == header[4..]).then_some(found)
}

fn eligible(assets: &str, base: &str, key: &str) -> bool {
    (assets == "assets/meshes" || assets == format!("{base}/assets/meshes"))
        && (1..=128).contains(&key.len())
        && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

#[cfg(target_arch = "wasm32")]
pub(crate) use web::read;

#[cfg(target_arch = "wasm32")]
mod web {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::pin::Pin;
    use std::time::Duration;

    use futures::StreamExt as _;
    use futures::channel::oneshot;
    use wasm_bindgen_futures::spawn_local;

    use crate::model_update_api::{base_url, model_capabilities, post_bytes};

    type Reply = oneshot::Sender<Option<Vec<u8>>>;
    type Requests = HashMap<String, Vec<Reply>>;
    thread_local! {
        // 同一时刻每个服务最多一组调度器，切换服务不会让迟到回包串到新来源。
        static PENDING: RefCell<HashMap<String, Requests>> = RefCell::default();
    }

    pub(crate) fn read(assets: &str, key: &str) -> Pin<Box<dyn Future<Output = Option<Vec<u8>>>>> {
        let base = base_url();
        let limit = model_capabilities(&base)
            .mesh_batch_max_keys
            .unwrap_or(0)
            .min(128) as usize;
        if limit < 2 || !super::eligible(assets, &base, key) {
            return Box::pin(async { None });
        }
        let (tx, rx) = oneshot::channel();
        let first = PENDING.with_borrow_mut(|pending| {
            let first = !pending.contains_key(&base);
            pending
                .entry(base.clone())
                .or_default()
                .entry(key.to_owned())
                .or_default()
                .push(tx);
            first
        });
        if first {
            // spawn_local 推迟至下一微任务，让 Bevy 本轮的其余网格先登记。
            spawn_local(flush(base, limit));
        }
        Box::pin(async move { rx.await.ok().flatten() })
    }

    async fn flush(base: String, limit: usize) {
        loop {
            let mut requests = PENDING.with_borrow_mut(|pending| {
                let queued = pending.get_mut(&base)?;
                if queued.is_empty() {
                    pending.remove(&base);
                    None
                } else {
                    Some(std::mem::take(queued))
                }
            });
            let Some(ref mut requests) = requests else {
                break;
            };
            let keys: Vec<_> = requests.keys().cloned().collect();
            if keys.len() < 2 {
                // 关闭发送端，单文件立即回到原有的 GET 调度。
                continue;
            }
            let endpoint = base.as_str();
            let mut batches = futures::stream::iter(keys.chunks(limit))
                .map(|chunk| async move {
                    let body = serde_json::json!({ "keys": chunk }).to_string();
                    let found = post_bytes(
                        endpoint,
                        "/api/v1/meshes/batch",
                        body,
                        Duration::from_secs(5),
                    )
                    .await
                    .ok()
                    .and_then(|bytes| super::decode(&bytes, chunk))
                    .unwrap_or_default();
                    (chunk, found)
                })
                .buffer_unordered(3);
            while let Some((chunk, mut found)) = batches.next().await {
                for key in chunk {
                    if let Some(mut waiters) = requests.remove(key) {
                        let bytes = found.remove(key);
                        if let Some(last) = waiters.pop() {
                            for tx in waiters {
                                let _ = tx.send(bytes.clone());
                            }
                            let _ = last.send(bytes);
                        }
                    }
                }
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
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded["a"], b"123456789");
        assert_eq!(decoded["b"], b"xyz");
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
}
