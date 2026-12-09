//! 无锁单生产者-单消费者（SPSC）有界 PCM 环形缓冲区。
//!
//! 生产者：解码线程（调用 push）；消费者：CPAL 音频回调（调用 pop_into）。
//! 使用 AtomicU32 存储 f32 的位模式，全程无锁、无 unsafe，
//! 满足"音频回调中不等待锁、不执行 I/O、不访问数据库"的要求。

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

pub struct PcmRingBuffer {
    /// 固定容量槽位，存 f32 的 IEEE-754 位模式
    slots: Vec<AtomicU32>,
    /// 容量（必须为 2 的幂，用掩码取模）
    mask: usize,
    /// 生产者写入序号（单调增长）
    write_seq: AtomicUsize,
    /// 消费者读取序号（单调增长）
    read_seq: AtomicUsize,
    /// 累计被消费者读走的样本数（交错），用于计算真实播放进度
    consumed_samples: AtomicU64,
}

impl PcmRingBuffer {
    /// capacity 会向上取整到 2 的幂
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.next_power_of_two().max(2);
        let slots = (0..cap).map(|_| AtomicU32::new(0.0f32.to_bits())).collect();
        Self {
            slots,
            mask: cap - 1,
            write_seq: AtomicUsize::new(0),
            read_seq: AtomicUsize::new(0),
            consumed_samples: AtomicU64::new(0),
        }
    }

    pub fn capacity(&self) -> usize {
        self.mask + 1
    }

    /// 当前可读样本数
    pub fn available(&self) -> usize {
        let write = self.write_seq.load(Ordering::Acquire);
        let read = self.read_seq.load(Ordering::Acquire);
        write.saturating_sub(read)
    }

    /// 剩余可写空间
    pub fn free_space(&self) -> usize {
        self.capacity() - self.available()
    }

    /// 生产者写入样本，返回实际写入数量（缓冲满时部分写入）
    pub fn push(&self, data: &[f32]) -> usize {
        let write = self.write_seq.load(Ordering::Relaxed);
        let read = self.read_seq.load(Ordering::Acquire);
        let free = self.capacity() - write.saturating_sub(read);
        let n = free.min(data.len());
        for i in 0..n {
            let idx = (write + i) & self.mask;
            self.slots[idx].store(data[i].to_bits(), Ordering::Relaxed);
        }
        if n > 0 {
            // Release 保证槽位写入对消费者可见
            self.write_seq.store(write + n, Ordering::Release);
        }
        n
    }

    /// 消费者读取样本到 out，返回实际读取数量（缓冲空时返回 0，调用方应填静音）
    pub fn pop_into(&self, out: &mut [f32]) -> usize {
        let read = self.read_seq.load(Ordering::Relaxed);
        let write = self.write_seq.load(Ordering::Acquire);
        let available = write.saturating_sub(read);
        let n = available.min(out.len());
        for i in 0..n {
            let idx = (read + i) & self.mask;
            let bits = self.slots[idx].load(Ordering::Relaxed);
            out[i] = f32::from_bits(bits);
        }
        if n > 0 {
            self.read_seq.store(read + n, Ordering::Release);
            self.consumed_samples.fetch_add(n as u64, Ordering::Relaxed);
        }
        n
    }

    /// 累计被读走的样本数（交错）
    pub fn consumed_samples(&self) -> u64 {
        self.consumed_samples.load(Ordering::Relaxed)
    }

    /// 清空缓冲区（切歌/停止时调用）。要求此时生产者已暂停。
    pub fn clear(&self) {
        // 先推进读序号到写序号，避免消费者读到半写数据
        let write = self.write_seq.load(Ordering::Acquire);
        self.read_seq.store(write, Ordering::Release);
        // 重置两者到 0（切歌时生产者在控制线程内调用，无并发生产者）
        self.write_seq.store(0, Ordering::Release);
        self.read_seq.store(0, Ordering::Release);
        self.consumed_samples.store(0, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_rounds_to_power_of_two() {
        let rb = PcmRingBuffer::new(1000);
        assert_eq!(rb.capacity(), 1024);
    }

    #[test    ]
    fn push_and_pop_preserves_data() {
        let rb = PcmRingBuffer::new(8);
        let data = [1.0f32, 2.0, 3.0, 4.0];
        assert_eq!(rb.push(&data), 4);
        assert_eq!(rb.available(), 4);
        let mut out = [0.0f32; 4];
        assert_eq!(rb.pop_into(&mut out), 4);
        assert_eq!(out, data);
        assert_eq!(rb.available(), 0);
    }

    #[test]
    fn bounded_write_when_full() {
        let rb = PcmRingBuffer::new(4);
        let data = [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0];
        assert_eq!(rb.push(&data), 4, "只能写入容量大小的数据");
        assert_eq!(rb.free_space(), 0);
        assert_eq!(rb.push(&[9.0]), 0);
    }

    #[test]
    fn wraparound_works() {
        let rb = PcmRingBuffer::new(4);
        rb.push(&[1.0, 2.0, 3.0, 4.0]);
        let mut tmp = [0.0; 4];
        rb.pop_into(&mut tmp);
        // 回绕写入
        rb.push(&[5.0, 6.0]);
        let mut out = [0.0; 2];
        rb.pop_into(&mut out);
        assert_eq!(out, [5.0, 6.0]);
    }

    #[test]
    fn clear_resets_buffer() {
        let rb = PcmRingBuffer::new(8);
        rb.push(&[1.0, 2.0, 3.0]);
        rb.clear();
        assert_eq!(rb.available(), 0);
    }
}
