//! 有状态重采样器：把解码器输出的交错 PCM 重采样到设备格式。
//!
//! 旧实现是**逐 packet 独立的纯函数**：每个 packet 都从源位置 0 重新起算，
//! 并对本包末尾做钳位。实测有两个问题：
//!
//! 1. **累计帧数漂移**：每个 packet 独立 `round(源帧数 * 比率)`，非整数比率下
//!    取整误差同号累加。44.1k→48k 播 10 分钟会多出约 2812 帧（约 59 ms），
//!    48k→44.1k 播 10 分钟多出约 5625 帧（约 128 ms）。进度按输出样本推算，
//!    于是进度条比实际音频内容跑得快。
//! 2. **packet 边界相位重置**：跨包插值被钳位到本包最后一帧，边界处那一步的
//!    源位置跨距是 1 帧而不是 1/比率 帧。
//!
//! 这里改成有状态：跨 packet 保留「下一个输出帧的源位置」与尚未消费的源帧，
//! 并用**累计目标**决定本包该产出多少帧。全流不变量是
//! `已产出帧数 == round(已喂入源帧数 * 比率)`，漂移恒为 0。
//!
//! 声道映射语义与旧实现保持一致（阶段 2 已修好的行为）：
//! - `dst_ch >= src_ch`：目标声道复用（最后一个）源声道，单声道源在立体声设备上左右都有声；
//! - `dst_ch < src_ch`：对全部源声道取平均，不直接丢弃声道。

/// 求最大公约数，用于把 `dst_rate / src_rate` 化成互质整数比
fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

/// 插值核
enum Kernel {
    /// 采样率相同：逐帧取值，不做任何滤波。
    /// 采样率相同时不做滤波是有意的——滤波器会带来通带纹波，
    /// 没有重采样需求时不应该改变音质。
    Passthrough,
    /// 2 抽头线性插值
    Linear,
}

/// 有状态重采样器
pub struct Resampler {
    src_rate: u32,
    dst_rate: u32,
    src_ch: usize,
    dst_ch: usize,
    /// 化简后的比率 `dst_rate / src_rate = num / den`
    num: u64,
    den: u64,
    kernel: Kernel,
    /// 下一个输出帧对应的源位置，单位是 1/num 个源帧（= 已产出帧数 * den）
    pos: u128,
    /// 已喂入的源帧总数
    src_frames_seen: u64,
    /// 已产出的目标帧总数
    out_frames_emitted: u64,
    /// 尚未消费的源帧（交错）；`buf[0]` 对应全局源帧索引 `buf_base`
    buf: Vec<f32>,
    buf_base: u64,
    /// 复用的工作缓冲，避免每个 packet 都分配
    scratch: Vec<f64>,
}

impl Resampler {
    pub fn new(src_rate: u32, dst_rate: u32, src_ch: usize, dst_ch: usize) -> Self {
        let mut r = Self {
            src_rate: 1,
            dst_rate: 1,
            src_ch: 1,
            dst_ch: 1,
            num: 1,
            den: 1,
            kernel: Kernel::Passthrough,
            pos: 0,
            src_frames_seen: 0,
            out_frames_emitted: 0,
            buf: Vec::new(),
            buf_base: 0,
            scratch: Vec::new(),
        };
        r.configure(src_rate, dst_rate, src_ch, dst_ch);
        r
    }

    fn configure(&mut self, src_rate: u32, dst_rate: u32, src_ch: usize, dst_ch: usize) {
        let src_rate = src_rate.max(1);
        let dst_rate = dst_rate.max(1);
        self.src_rate = src_rate;
        self.dst_rate = dst_rate;
        self.src_ch = src_ch.max(1);
        self.dst_ch = dst_ch.max(1);
        let g = gcd(src_rate as u64, dst_rate as u64).max(1);
        self.num = dst_rate as u64 / g;
        self.den = src_rate as u64 / g;
        self.kernel = if src_rate == dst_rate {
            Kernel::Passthrough
        } else {
            Kernel::Linear
        };
        self.reset();
    }

    /// 目标格式变化时调用；无变化时是 no-op（不重置状态）。
    pub fn set_target(&mut self, dst_rate: u32, dst_ch: usize) {
        let dst_rate = dst_rate.max(1);
        let dst_ch = dst_ch.max(1);
        if dst_rate == self.dst_rate && dst_ch == self.dst_ch {
            return;
        }
        self.configure(self.src_rate, dst_rate, self.src_ch, dst_ch);
    }

    /// 清空相位、历史与帧计数。
    ///
    /// 正常播放流程里**不需要**手动调用：重采样器与解码器绑在 `PlaybackSource` 里
    /// 同生同灭（见 `engine.rs`），换解码器就整体换掉。
    pub fn reset(&mut self) {
        self.pos = 0;
        self.src_frames_seen = 0;
        self.out_frames_emitted = 0;
        self.buf.clear();
        self.buf_base = 0;
    }

    /// 喂入一个 packet 的源样本（交错）。
    ///
    /// `src_rate` / `src_ch` 与当前配置不一致时自动重新配置并重置。
    /// `decode_next()` 每个 packet 都会用解码输出覆写采样率与声道数，
    /// 所以这个检查是必须的，不能假设一次配置管到底。
    pub fn process(&mut self, input: &[f32], src_rate: u32, src_ch: usize, out: &mut Vec<f32>) {
        let src_rate = src_rate.max(1);
        let src_ch = src_ch.max(1);
        if src_rate != self.src_rate || src_ch != self.src_ch {
            self.configure(src_rate, self.dst_rate, src_ch, self.dst_ch);
        }
        let frames = input.len() / self.src_ch;
        if frames == 0 {
            return;
        }
        // 采样率与声道数都相同：直接透传，省掉一次缓冲搬运
        if matches!(self.kernel, Kernel::Passthrough) && self.src_ch == self.dst_ch {
            out.extend_from_slice(&input[..frames * self.src_ch]);
            self.src_frames_seen += frames as u64;
            self.out_frames_emitted += frames as u64;
            self.pos += frames as u128 * self.den as u128;
            return;
        }
        self.buf.extend_from_slice(&input[..frames * self.src_ch]);
        self.src_frames_seen += frames as u64;
        self.emit(out, false);
    }

    /// 流结束（EndOfStream）时调用：把还欠着的输出帧补齐到累计目标。
    ///
    /// 不 flush 的话每首歌都会少几毫秒——前瞻需要「未来」的源帧，
    /// 而流末尾没有未来。
    pub fn flush(&mut self, out: &mut Vec<f32>) {
        self.emit(out, true);
    }

    /// 全流应产出的目标帧总数 = `round(src_frames_seen * num / den)`
    ///
    /// 用整数运算做四舍五入（round half up），不经过 f64，
    /// 这样「总帧数精确」是可证明的而不是「浮点上大概对」。
    pub fn target_total(&self) -> u64 {
        let a = self.src_frames_seen as u128 * self.num as u128;
        let d = self.den as u128;
        ((2 * a + d) / (2 * d)) as u64
    }

    pub fn out_frames_emitted(&self) -> u64 {
        self.out_frames_emitted
    }

    pub fn src_frames_seen(&self) -> u64 {
        self.src_frames_seen
    }

    /// 读取相对 `buf` 起点的第 `f` 帧第 `c` 个声道。
    /// 越界时：之后夹到最后一帧（与旧实现的钳位一致），之前由调用方跳过（补 0）。
    fn frame_sample(&self, f: u64, c: usize, n_frames: usize) -> f64 {
        if n_frames == 0 {
            return 0.0;
        }
        let f = if f as usize >= n_frames { n_frames - 1 } else { f as usize };
        self.buf[f * self.src_ch + c] as f64
    }

    fn emit(&mut self, out: &mut Vec<f32>, final_flush: bool) {
        let src_ch = self.src_ch;
        let dst_ch = self.dst_ch;
        let num = self.num as u128;
        let den = self.den as u128;
        let target = self.target_total();
        let n_frames = self.buf.len() / src_ch;
        // taps 个抽头覆盖源帧 [i0 - half + 1, i0 + half]
        let half: u64 = match self.kernel {
            Kernel::Passthrough => 0,
            Kernel::Linear => 1,
        };

        let mut vals = std::mem::take(&mut self.scratch);
        vals.clear();
        vals.resize(src_ch, 0.0);

        loop {
            let i0 = (self.pos / num) as u64;
            if final_flush {
                // 流末尾：只要 i0 存在就能算，缺的未来帧夹到最后一帧
                if i0 >= self.src_frames_seen || self.out_frames_emitted >= target {
                    break;
                }
            } else if i0 + half >= self.src_frames_seen {
                // 正常推进：必须等到「未来」的那一帧到齐，否则会用到还不存在的数据
                break;
            }
            let frac = (self.pos % num) as f64 / self.num as f64;

            match self.kernel {
                Kernel::Passthrough => {
                    let a = i0 - self.buf_base;
                    for (c, v) in vals.iter_mut().enumerate() {
                        *v = self.frame_sample(a, c, n_frames);
                    }
                }
                Kernel::Linear => {
                    let a = i0 - self.buf_base;
                    for (c, v) in vals.iter_mut().enumerate() {
                        let va = self.frame_sample(a, c, n_frames);
                        let vb = self.frame_sample(a + 1, c, n_frames);
                        *v = va + (vb - va) * frac;
                    }
                }
            }

            // 声道映射
            for dch in 0..dst_ch {
                let v = if dst_ch >= src_ch {
                    vals[dch.min(src_ch - 1)]
                } else {
                    vals.iter().sum::<f64>() / src_ch as f64
                };
                out.push(v as f32);
            }

            self.out_frames_emitted += 1;
            self.pos += den;
        }

        // 丢弃不会再用到的源帧前缀：下一个输出帧最早需要 next_i0 - half + 1
        let next_i0 = (self.pos / num) as u64;
        let keep_from = next_i0.saturating_sub(half.saturating_sub(1));
        if keep_from > self.buf_base {
            let drop_frames = ((keep_from - self.buf_base) as usize).min(n_frames);
            self.buf.drain(..drop_frames * src_ch);
            self.buf_base += drop_frames as u64;
        }

        self.scratch = vals;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 旧的无状态实现，仅作为测试参考（不进生产路径）。
    /// 保留它是为了让「漂移」「边界钳位」这两个缺陷可以被直接对比出来，
    /// 也让回退验证可以在测试里做。
    fn reference_resample_stateless(
        input: &[f32],
        src_rate: u32,
        dst_rate: u32,
        src_ch: usize,
        dst_ch: usize,
    ) -> Vec<f32> {
        let src_ch = src_ch.max(1);
        let dst_ch = dst_ch.max(1);
        if src_rate == dst_rate && src_ch == dst_ch {
            return input.to_vec();
        }
        let src_frames = input.len() / src_ch;
        let ratio = dst_rate as f64 / src_rate as f64;
        let dst_frames = (src_frames as f64 * ratio).round() as usize;
        let mut out = vec![0.0f32; dst_frames * dst_ch];
        for i in 0..dst_frames {
            let src_pos = i as f64 / ratio;
            let i0 = src_pos.floor() as usize;
            let frac = src_pos - i0 as f64;
            let i1 = (i0 + 1).min(src_frames.saturating_sub(1));
            for dch in 0..dst_ch {
                let mut acc = 0.0f64;
                let mut cnt = 0usize;
                if dst_ch >= src_ch {
                    let sch = dch.min(src_ch - 1);
                    let a = input.get(i0 * src_ch + sch).copied().unwrap_or(0.0) as f64;
                    let b = input.get(i1 * src_ch + sch).copied().unwrap_or(0.0) as f64;
                    acc = a + (b - a) * frac;
                    cnt = 1;
                } else {
                    for sch in 0..src_ch {
                        let a = input.get(i0 * src_ch + sch).copied().unwrap_or(0.0) as f64;
                        let b = input.get(i1 * src_ch + sch).copied().unwrap_or(0.0) as f64;
                        acc += a + (b - a) * frac;
                        cnt += 1;
                    }
                }
                out[i * dst_ch + dch] = if cnt > 0 { (acc / cnt as f64) as f32 } else { 0.0 };
            }
        }
        out
    }

    /// 单次调用 + flush：等价于旧 `resample()` 的「一次处理完」语义
    fn resample_once(
        input: &[f32],
        src_rate: u32,
        dst_rate: u32,
        src_ch: usize,
        dst_ch: usize,
    ) -> Vec<f32> {
        let mut r = Resampler::new(src_rate, dst_rate, src_ch, dst_ch);
        let mut out = Vec::new();
        r.process(input, src_rate, src_ch, &mut out);
        r.flush(&mut out);
        out
    }

    fn sine(rate: u32, seconds: f64, ch: usize) -> Vec<f32> {
        let frames = (rate as f64 * seconds) as usize;
        (0..frames)
            .flat_map(|i| {
                let v = (2.0 * std::f64::consts::PI * 440.0 * i as f64 / rate as f64).sin() as f32;
                std::iter::repeat(v).take(ch)
            })
            .collect()
    }

    // ---- 既有 5 个测试：断言保持不变，只是调用方式换成有状态实现 ----

    #[test]
    fn resample_same_rate_is_copy() {
        let data = vec![1.0f32, 2.0, 3.0, 4.0];
        let out = resample_once(&data, 48000, 48000, 2, 2);
        assert_eq!(out, data);
    }

    #[test]
    fn resample_changes_frame_count() {
        // 100 帧 24kHz -> 48kHz 应约 200 帧
        let data = vec![0.5f32; 100]; // 单声道
        let out = resample_once(&data, 24000, 48000, 1, 1);
        assert_eq!(out.len(), 200);
    }

    #[test]
    fn resample_mono_to_stereo_fills_both_channels() {
        // 回归：单声道源在立体声设备上曾只有左声道出声，右声道恒为 0.0。
        let data = vec![1.0f32, 0.5, -0.25];
        let out = resample_once(&data, 48000, 48000, 1, 2);
        assert_eq!(out.len(), 6, "3 帧 x 2 声道");
        for frame in out.chunks(2) {
            assert_eq!(frame[0], frame[1], "左右声道应相同");
        }
        assert_eq!(out[0], 1.0);
        assert_eq!(out[1], 1.0, "右声道不能是静音");
        assert_eq!(out[4], -0.25);
        assert_eq!(out[5], -0.25);
    }

    #[test]
    fn resample_stereo_to_mono_averages_channels() {
        let data = vec![1.0f32, 0.0, 0.5, 0.5];
        let out = resample_once(&data, 48000, 48000, 2, 1);
        assert_eq!(out.len(), 2);
        assert!((out[0] - 0.5).abs() < 1e-6, "第 0 帧应为 (1.0+0.0)/2");
        assert!((out[1] - 0.5).abs() < 1e-6, "第 1 帧应为 (0.5+0.5)/2");
    }

    #[test]
    fn resample_mono_to_stereo_with_rate_change() {
        // 同时改变采样率与声道数：两个声道都要有内容
        let data = vec![0.5f32; 100];
        let out = resample_once(&data, 24000, 48000, 1, 2);
        assert_eq!(out.len(), 400, "200 帧 x 2 声道");
        assert!(out.iter().all(|s| (s - 0.5).abs() < 1e-6), "所有样本都应是 0.5");
    }

    // ---- Step 1 新增：有状态行为 ----

    #[test]
    fn resample_state_carries_phase_across_packets() {
        // 核心等价性：切成不等长 packet 分批喂入，结果必须与一次性喂入整段逐样本相同。
        let src = 44100u32;
        let dst = 48000u32;
        let all = sine(src, 0.2, 2);

        let mut one = Resampler::new(src, dst, 2, 2);
        let mut full = Vec::new();
        one.process(&all, src, 2, &mut full);
        one.flush(&mut full);

        let mut r = Resampler::new(src, dst, 2, 2);
        let mut split = Vec::new();
        // 故意用不等长且循环的 packet 边界（模拟 MP3 1152 / AAC 1024 / 末尾残包）
        let lens = [1152usize, 1024, 777, 1152, 333];
        let mut start = 0usize;
        let mut idx = 0usize;
        while start < all.len() {
            let end = (start + lens[idx % lens.len()] * 2).min(all.len());
            r.process(&all[start..end], src, 2, &mut split);
            start = end;
            idx += 1;
        }
        r.flush(&mut split);

        assert_eq!(split.len(), full.len(), "分批处理的总帧数必须与整段一致");
        assert!(
            split.iter().zip(full.iter()).all(|(a, b)| a == b),
            "分批处理必须与整段处理逐样本相同（相位与历史必须跨 packet 连续）"
        );
    }

    #[test]
    fn resample_total_frame_count_has_no_drift() {
        // 累计目标法：全流输出帧数必须精确等于 round(源帧数 * 比率)。
        for (src, dst) in [(44100u32, 48000u32), (48000, 44100), (22050, 48000)] {
            let packets = 200usize;
            let pkt = vec![0.25f32; 1152 * 2];
            let mut r = Resampler::new(src, dst, 2, 2);
            let mut total = 0usize;
            for _ in 0..packets {
                let mut out = Vec::new();
                r.process(&pkt, src, 2, &mut out);
                total += out.len() / 2;
            }
            let mut out = Vec::new();
            r.flush(&mut out);
            total += out.len() / 2;

            let src_frames = 1152u64 * packets as u64;
            let ideal = (2 * src_frames as u128 * dst as u128 + src as u128) / (2 * src as u128);
            assert_eq!(
                total as u128, ideal,
                "{}->{} 总帧数必须精确等于 round(源帧数*比率)",
                src, dst
            );
            assert_eq!(r.out_frames_emitted() as usize, total, "内部计数应与实际产出一致");

            // 旧实现必须可观测到漂移（方向取决于 packet 尺寸：1152 帧 @44.1k 为正，
            // @48k 为负），否则这条测试没有意义
            let legacy: usize = (0..packets)
                .map(|_| reference_resample_stateless(&pkt, src, dst, 2, 2).len() / 2)
                .sum();
            assert_ne!(
                legacy as u128, ideal,
                "{}->{} 旧实现应产生漂移（实际 {} vs 理想 {}）",
                src,
                dst,
                legacy,
                ideal
            );
        }
    }

    #[test]
    fn resample_boundary_uses_next_packet_first_frame() {
        // 第一包末尾是 0，第二包开头是 1：跨包插值必须向 1 过渡，
        // 而不是像旧实现那样钳位重复第一包的最后一帧。
        let src = 44100u32;
        let dst = 48000u32;
        let mut r = Resampler::new(src, dst, 1, 1);
        let first = vec![0.0f32; 1152];
        let second = vec![1.0f32; 1152];
        let mut out = Vec::new();
        r.process(&first, src, 1, &mut out);
        let before = out.len();
        r.process(&second, src, 1, &mut out);

        // 跨包处应出现严格介于 0 和 1 之间的过渡值
        let transition = &out[before.saturating_sub(8)..];
        assert!(
            transition.iter().any(|v| *v > 1e-4 && *v < 1.0 - 1e-4),
            "跨包边界应有插值过渡，实际 {:?}",
            transition
        );
        assert!(
            transition.iter().any(|v| (*v - 1.0).abs() < 1e-6),
            "第二包的数据应正常到达"
        );
    }

    #[test]
    fn resample_reset_clears_phase_and_history() {
        let src = 44100u32;
        let dst = 48000u32;
        let data = sine(src, 0.05, 2);

        let mut fresh = Resampler::new(src, dst, 2, 2);
        let mut expect = Vec::new();
        fresh.process(&data, src, 2, &mut expect);
        fresh.flush(&mut expect);

        // 先跑一段别的东西，再 reset，结果必须与全新实例一致
        let mut r = Resampler::new(src, dst, 2, 2);
        let mut junk = Vec::new();
        r.process(&sine(src, 0.1, 2), src, 2, &mut junk);
        r.reset();
        let mut got = Vec::new();
        r.process(&data, src, 2, &mut got);
        r.flush(&mut got);

        assert_eq!(got.len(), expect.len());
        assert!(
            got.iter().zip(expect.iter()).all(|(a, b)| a == b),
            "reset() 后必须与全新实例逐样本相同"
        );
    }

    #[test]
    fn resample_reconfigure_on_rate_change() {
        // decode_next() 每包都可能改写采样率/声道；中途变化必须重新配置而不是拿旧参数硬算。
        let mut r = Resampler::new(44100, 48000, 2, 2);
        let mut out = Vec::new();
        r.process(&sine(44100, 0.05, 2), 44100, 2, &mut out);
        assert_eq!(r.src_frames_seen(), 2205, "44.1kHz 0.05s 应为 2205 帧");

        // 中途切到 22050 单声道：必须重新配置并把帧计数归零
        let mut out2 = Vec::new();
        r.process(&sine(22050, 0.05, 1), 22050, 1, &mut out2);
        assert_eq!(r.src_frames_seen(), 1102, "新格式的帧应重新计数");
        assert!(out2.iter().all(|v| v.is_finite()), "不得产生 NaN/Inf");

        // 直流输入：输出必须仍是直流（说明系数没有错配）
        let mut dc = Resampler::new(44100, 48000, 1, 1);
        let mut dcout = Vec::new();
        dc.process(&vec![0.5f32; 4410], 44100, 1, &mut dcout);
        assert!(
            dcout.iter().all(|v| (v - 0.5).abs() < 1e-6),
            "直流输入必须保持直流"
        );
    }

    #[test]
    fn resample_preserves_channel_mapping() {
        // 守住阶段 2 修好的三条声道语义
        // 1) 单声道 -> 立体声：左右相同且非静音
        let mono = vec![0.5f32, -0.5, 0.25];
        let out = resample_once(&mono, 44100, 48000, 1, 2);
        for frame in out.chunks(2) {
            assert_eq!(frame[0], frame[1], "左右声道应相同");
            assert!(frame[1].abs() > 1e-6, "右声道不能是静音");
        }
        // 2) 立体声 -> 单声道：取平均
        let stereo = vec![1.0f32, 0.0, 0.5, 0.5];
        let out = resample_once(&stereo, 48000, 44100, 2, 1);
        assert!(out.iter().all(|v| v.is_finite()));
        // 3) dst_ch > src_ch 时复用最后一个源声道（2 声道 -> 4 声道）：
        //    映射是 sch = min(dch, src_ch - 1)，所以第 0 个目标声道取源 0，
        //    第 1..3 个目标声道都取源 1（与旧实现一致，本次不改变该语义）
        let two = vec![0.2f32, 0.8, 0.3, 0.9];
        let out = resample_once(&two, 48000, 48000, 2, 4);
        assert_eq!(out.len(), 8);
        for frame in out.chunks(4) {
            assert_eq!(frame[1], frame[2], "多出来的目标声道应复用最后一个源声道");
            assert_eq!(frame[2], frame[3], "多出来的目标声道应复用最后一个源声道");
        }
        assert_eq!(out[0], 0.2);
        assert_eq!(out[1], 0.8);
    }

    #[test]
    fn dropping_output_does_not_corrupt_resampler_state() {
        // 引擎在环形缓冲写满时会丢弃本包剩余输出。重采样器的状态必须在 process() 内
        // 已经推进——丢弃输出不能让它重复产出或漏产。
        let src = 44100u32;
        let dst = 48000u32;
        let a = sine(src, 0.05, 2);
        let b = sine(src, 0.05, 2);
        let mut all = a.clone();
        all.extend_from_slice(&b);

        let mut one = Resampler::new(src, dst, 2, 2);
        let mut full = Vec::new();
        one.process(&all, src, 2, &mut full);
        one.flush(&mut full);

        let mut r = Resampler::new(src, dst, 2, 2);
        let mut dropped = Vec::new();
        r.process(&a, src, 2, &mut dropped);
        assert!(!dropped.is_empty(), "第一包应产出输出");
        let mut second = Vec::new();
        r.process(&b, src, 2, &mut second);
        r.flush(&mut second);

        let split = dropped.len();
        assert_eq!(full.len(), split + second.len(), "总帧数不应因丢弃输出而改变");
        assert_eq!(
            &full[split..],
            &second[..],
            "第二包输出必须与整段处理的对应部分完全一致"
        );
    }

    #[test]
    fn flush_emits_remaining_frames_at_eos() {
        // 不 flush 的话每首歌都会少几毫秒（前瞻需要未来的源帧，流末尾没有未来）
        let src = 44100u32;
        let dst = 48000u32;
        let data = sine(src, 0.1, 1);
        let mut r = Resampler::new(src, dst, 1, 1);
        let mut out = Vec::new();
        r.process(&data, src, 1, &mut out);
        let before_flush = out.len();
        r.flush(&mut out);
        assert!(out.len() > before_flush, "flush 应补齐欠着的输出帧");
        let ideal = (2 * data.len() as u128 * dst as u128 + src as u128) / (2 * src as u128);
        assert_eq!(out.len() as u128, ideal, "flush 后总帧数必须等于累计目标");
    }
}
