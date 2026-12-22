//! 一个 PMB1 回包只分配一份字节。各读者独立消费自己的范围，读完即释放整包引用。
use bevy::asset::io::{Reader, STACK_FUTURE_SIZE};
use bevy::asset::io::{ReaderNotSeekableError, SeekableReader, StackFuture};
use bevy::tasks::futures_lite::AsyncRead;
use std::{
    ops::Range,
    pin::Pin,
    sync::{Arc, OnceLock},
    task::{Context, Poll},
};

#[derive(Default, Clone, Copy)]
pub(crate) struct CopyStats {
    pub batch_bytes: u64,
    pub copied_bytes: u64,
    pub shared_bytes: u64,
    pub moved_bytes: u64,
}

thread_local! {
    static STATS: std::cell::Cell<CopyStats> = std::cell::Cell::new(CopyStats::default());
}

pub(crate) fn snapshot() -> CopyStats {
    STATS.with(|s| s.get())
}

fn account(update: impl FnOnce(&mut CopyStats)) {
    STATS.with(|slot| {
        let mut current = slot.get();
        update(&mut current);
        slot.set(current);
    });
}

#[derive(Clone)]
enum Source {
    Owned(Vec<u8>),
    Shared(Arc<Vec<u8>>),
}

#[derive(Clone)]
pub struct MeshBytes {
    source: Source,
    range: Range<usize>,
}

impl MeshBytes {
    pub(super) fn owned(bytes: Vec<u8>) -> Self {
        let len = bytes.len();
        Self {
            source: Source::Owned(bytes),
            range: 0..len,
        }
    }

    /// 调用方已完成帧头、长度、填充和尾标校验。范围不包含对齐填充。
    pub fn shared(bytes: Arc<Vec<u8>>, range: Range<usize>) -> Option<Self> {
        bytes.get(range.clone())?;
        static SHARING: OnceLock<bool> = OnceLock::new();
        let shared = *SHARING.get_or_init(|| crate::scene_hints::enabled("scene_share", true));
        let len = range.len() as u64;
        account(|stats| {
            stats.batch_bytes += len;
            if shared {
                stats.shared_bytes += len;
            } else {
                stats.copied_bytes += len;
            }
        });
        if shared {
            Some(Self {
                source: Source::Shared(bytes),
                range,
            })
        } else {
            Some(Self::owned(bytes[range].to_vec()))
        }
    }

    fn remaining(&self) -> &[u8] {
        let bytes = match &self.source {
            Source::Owned(v) => v.as_slice(),
            Source::Shared(p) => p.as_slice(),
        };
        &bytes[self.range.clone()]
    }
}

impl AsyncRead for MeshBytes {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        out: &mut [u8],
    ) -> Poll<std::io::Result<usize>> {
        let used = out.len().min(self.range.len());
        out[..used].copy_from_slice(&self.remaining()[..used]);
        self.range.start += used;
        if self.range.is_empty() {
            *self = Self::owned(Vec::new());
        }
        Poll::Ready(Ok(used))
    }
}

impl Reader for MeshBytes {
    // 源字节在顺序读完时释放，不能再向后定位。
    fn seekable(&mut self) -> Result<&mut dyn SeekableReader, ReaderNotSeekableError> {
        Err(ReaderNotSeekableError)
    }

    fn read_to_end<'a>(
        &'a mut self,
        buf: &'a mut Vec<u8>,
    ) -> StackFuture<'a, std::io::Result<usize>, STACK_FUTURE_SIZE> {
        StackFuture::from(async move {
            let len = self.range.len();
            if let Source::Owned(bytes) = &mut self.source
                && self.range.start == 0
                && buf.is_empty()
            {
                *buf = std::mem::take(bytes);
                account(|stats| stats.moved_bytes += len as u64);
            } else {
                buf.extend_from_slice(self.remaining());
                account(|stats| stats.copied_bytes += len as u64);
            }
            *self = Self::owned(Vec::new());
            Ok(len)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::FutureExt;

    #[test]
    fn independent_ranges_release_buffer_and_never_leak_padding() {
        let packet = Arc::new(vec![1, 2, 3, 0, 0, 6, 7, 8, 9, 0]);
        let mut a = MeshBytes {
            source: Source::Shared(packet.clone()),
            range: 0..3,
        };
        let mut b = MeshBytes {
            source: Source::Shared(packet.clone()),
            range: 5..9,
        };
        let mut other = a.clone();
        let mut bytes = vec![4];
        let mut cx = Context::from_waker(std::task::Waker::noop());
        let mut chunk = [0u8; 1];
        assert!(matches!(
            Pin::new(&mut a).poll_read(&mut cx, &mut chunk),
            Poll::Ready(Ok(1))
        ));
        assert_eq!(chunk, [1]);
        assert_eq!(
            a.read_to_end(&mut bytes).now_or_never().unwrap().unwrap(),
            2
        );
        assert_eq!(bytes, [4, 2, 3]);
        assert_eq!(
            a.read_to_end(&mut bytes).now_or_never().unwrap().unwrap(),
            0
        );
        bytes.clear();
        b.read_to_end(&mut bytes).now_or_never().unwrap().unwrap();
        assert_eq!(bytes, [6, 7, 8, 9]);
        bytes.clear();
        other
            .read_to_end(&mut bytes)
            .now_or_never()
            .unwrap()
            .unwrap();
        assert_eq!(bytes, [1, 2, 3]);
        assert_eq!(Arc::strong_count(&packet), 1);
    }
    #[test]
    fn invalid_ranges_do_not_construct_readers() {
        let data = Arc::new(vec![0; 8]);
        assert!(MeshBytes::shared(data.clone(), 1..9).is_none());
        let start = 6;
        assert!(MeshBytes::shared(data, start..3).is_none());
    }

    #[test]
    fn single_file_transfers_the_allocation_to_the_loader() {
        let input = vec![7; 4096];
        let ptr = input.as_ptr();
        let mut reader = MeshBytes::owned(input);
        let mut output = Vec::new();
        assert!(reader.seekable().is_err());
        reader
            .read_to_end(&mut output)
            .now_or_never()
            .unwrap()
            .unwrap();
        assert_eq!(output.as_ptr(), ptr);
        assert_eq!(output.len(), 4096);
    }

    #[test]
    fn metrics_count_data_not_padding_and_drop_releases_the_packet() {
        let before = snapshot();
        let packet = Arc::new(vec![1, 2, 3, 4, 5, 6, 7, 8]);
        let mut reader = MeshBytes::shared(packet.clone(), 2..6).unwrap();
        let mut bytes = Vec::new();
        reader
            .read_to_end(&mut bytes)
            .now_or_never()
            .unwrap()
            .unwrap();
        let after = snapshot();
        assert_eq!(after.batch_bytes - before.batch_bytes, 4);
        assert_eq!(after.copied_bytes - before.copied_bytes, 4);
        assert_eq!(bytes, [3, 4, 5, 6]);
        assert_eq!(Arc::strong_count(&packet), 1);
        let cancelled = MeshBytes {
            source: Source::Shared(packet.clone()),
            range: 0..4,
        };
        drop(cancelled);
        assert_eq!(Arc::strong_count(&packet), 1);
    }
}
