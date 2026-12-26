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
        for (i, &sample) in data.iter().take(n).enumerate() {
            let idx = (write + i) & self.mask;
            self.slots[idx].store(sample.to_bits(), Ordering::Relaxed);
        }
        if n > 0 {
            // Release 保证槽位写入对消费者可见
            self.write_seq.store(write + n, Ordering::Release);
        }
        n
    }

    /// 消费者读取样本到 out，返回实际读取数量（缓冲空时返回 0，调用方应填静音）
    ///
    /// 读序号用 CAS 推进而不是直接 store：`clear()` 与本方法会并发（切歌 / Seek / 停止
    /// 都会清缓冲，而音频回调线程一直在跑）。直接 store 会把 clear 之前的旧 `read + n`
    /// 写回去，得到 `read_seq > write_seq` 的破坏状态——`available()` 之后恒为 0，
    /// 缓冲永久表现为空，表现为整首无声且进度不走。
    /// CAS 失败说明期间发生了清空：本次读到的样本作废，返回 0 让调用方填静音。
    pub fn pop_into(&self, out: &mut [f32]) -> usize {
        let read = self.read_seq.load(Ordering::Relaxed);
        let write = self.write_seq.load(Ordering::Acquire);
        let available = write.saturating_sub(read);
        let n = available.min(out.len());
        for (i, slot) in out.iter_mut().take(n).enumerate() {
            let idx = (read + i) & self.mask;
            let bits = self.slots[idx].load(Ordering::Relaxed);
            *slot = f32::from_bits(bits);
        }
        if n > 0 {
            if self
                .read_seq
                .compare_exchange(read, read + n, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return 0;
            }
            self.consumed_samples.fetch_add(n as u64, Ordering::Relaxed);
        }
        n
    }

    /// 累计被读走的样本数（交错）
    pub fn consumed_samples(&self) -> u64 {
        self.consumed_samples.load(Ordering::Relaxed)
    }

    /// 清空缓冲区（切歌/停止时调用）。
    ///
    /// 生产者必须已暂停（clear 与 push 都在解码/控制线程内调用，无并发生产者）。
    /// 消费者（CPAL 音频回调）不会暂停，由 `pop_into` 的 CAS 保证旧读序号不会覆盖这里的新值。
    ///
    /// 故意只做「把读序号推进到写序号」这一步，**不把两个序号重置回 0**：
    /// 重置会让「消费者已加载旧读序号、随后 clear()」的竞态无法被 CAS 拦截
    /// （旧值恰好等于重置后的 0 时 CAS 会成功），从而写回 read_seq > write_seq，
    /// 缓冲从此永久表现为空。序号保持单调递增，CAS 才能可靠拒绝一切过期读序号。
    pub fn clear(&self) {
        let write = self.write_seq.load(Ordering::Acquire);
        self.read_seq.store(write, Ordering::Release);
        self.consumed_samples.store(0, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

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

    #[test]
    fn stale_read_seq_is_rejected_after_clear() {
        // 竞态时序的确定性复现：消费者先读出 read/write，控制线程随后 clear()，
        // 消费者再按旧值推进读序号。旧实现直接 store，会得到 read_seq > write_seq，
        // 之后 available() 恒为 0（缓冲永久失效）。
        // 现在 pop_into 用 CAS，旧值必然失败。
        let rb = PcmRingBuffer::new(8);
        rb.push(&[1.0, 2.0, 3.0, 4.0]);
        let stale_read = rb.read_seq.load(Ordering::Relaxed);
        let stale_write = rb.write_seq.load(Ordering::Acquire);
        assert_eq!(stale_write - stale_read, 4);

        rb.clear();

        let advanced = rb
            .read_seq
            .compare_exchange(stale_read, stale_read + 4, Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
        assert!(!advanced, "清空后旧读序号必须失效，否则缓冲会永久为空");
        assert_eq!(rb.available(), 0);
    }

    #[test]
    fn clear_concurrent_with_pop_keeps_buffer_usable() {
        // 真实并发压测：消费者线程持续 pop_into，生产者线程反复 push + clear。
        // 关键不变量是 read_seq <= write_seq；一旦破坏，缓冲会永久表现为空。
        let rb = Arc::new(PcmRingBuffer::new(1024));
        let consumer = {
            let rb = rb.clone();
            std::thread::spawn(move || {
                let mut out = [0.0f32; 256];
                for _ in 0..40_000 {
                    rb.pop_into(&mut out);
                }
            })
        };
        for _ in 0..4_000 {
            rb.push(&[0.25f32; 128]);
            rb.clear();
        }
        consumer.join().unwrap();

        let read = rb.read_seq.load(Ordering::Acquire);
        let write = rb.write_seq.load(Ordering::Acquire);
        assert!(
            read <= write,
            "read_seq({}) > write_seq({}) 会让缓冲永久为空",
            read,
            write
        );

        // 清空后仍可正常写入与读取
        rb.clear();
        rb.push(&[1.0, 2.0, 3.0]);
        let mut out = [0.0f32; 3];
        assert_eq!(rb.pop_into(&mut out), 3);
        assert_eq!(out, [1.0, 2.0, 3.0]);
    }
}
