//! 云端曲目"取不到播放地址"的结构化原因。
//!
//! 关键区分（两者不能混为一谈）：
//! - **版权限制（Copyright）**：平台没有提供可播地址（未获授权、已下架、区域限制）。
//!   与用户是否会员无关，换会员也放不了。
//! - **会员权益限制（VipRequired）**：接口明确返回会员/付费/试听片段等信号，
//!   说明曲目本身可播，但当前账号权益不足。
//!
//! 另有请求频控、登录失效、加密格式等情形，单独归类，避免都被写成"版权/会员限制"。

use serde::Serialize;

/// 无法获取播放地址的原因分类
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockReason {
    /// 平台未提供可播地址：未获授权 / 已下架 / 区域限制（与会员身份无关）
    Copyright,
    /// 曲目需要酷狗会员或付费购买，当前账号权益不足
    VipRequired,
    /// 请求过于频繁或触发风控，稍后重试即可
    RateLimited,
    /// 登录态失效，需要重新登录
    AuthRequired,
    /// 接口只返回加密容器（.mgg），当前解码器不支持
    UnsupportedFormat,
    /// 网络异常 / 服务端错误
    Network,
    /// 本次解析/缓冲被新的用户操作主动取消（切歌 / 暂停 / 停止），非故障
    Cancelled,
    /// 其他未归类原因
    Unknown,
}

impl BlockReason {
    /// 是否应该自动跳到下一首。
    ///
    /// 版权/会员/格式问题换下一首才有意义；频控与登录失效继续跳只会加重风控，
    /// 因此这里让播放停下来并提示用户。
    pub fn should_skip(self) -> bool {
        matches!(
            self,
            BlockReason::Copyright
                | BlockReason::VipRequired
                | BlockReason::UnsupportedFormat
                | BlockReason::Unknown
        )
    }

    /// 失败缓存时长（秒）。0 表示不缓存（例如登录失效，重新登录后应立即重试）。
    pub fn cache_ttl_secs(self) -> u64 {
        match self {
            BlockReason::Copyright => 600,
            BlockReason::VipRequired => 600,
            BlockReason::UnsupportedFormat => 1800,
            // 未知异常（如瞬时解析/解码失败）不宜长缓存，避免用户稍后重播仍被挡住
            BlockReason::Unknown => 15,
            // 频控退避要短，避免用户"等一会儿再点"仍然被缓存挡住
            BlockReason::RateLimited => 20,
            BlockReason::Network => 10,
            BlockReason::AuthRequired | BlockReason::Cancelled => 0,
        }
    }

    /// 简短分类名（日志/错误前缀用）
    pub fn label(self) -> &'static str {
        match self {
            BlockReason::Copyright => "版权限制",
            BlockReason::VipRequired => "会员权益限制",
            BlockReason::RateLimited => "请求频控",
            BlockReason::AuthRequired => "登录失效",
            BlockReason::UnsupportedFormat => "加密格式不支持",
            BlockReason::Network => "网络异常",
            BlockReason::Cancelled => "已取消",
            BlockReason::Unknown => "原因未知",
        }
    }

    /// 用户可见文案。明确区分"平台没版权"和"你的会员不够"。
    pub fn user_message(self, title: &str, detail: &str) -> String {
        let detail = detail.trim();
        match self {
            BlockReason::Copyright => format!(
                "「{}」暂无可播版权（平台未获授权或已下架），与你的会员身份无关{}",
                title,
                if detail.is_empty() { String::new() } else { format!("（{}）", detail) }
            ),
            BlockReason::VipRequired => format!(
                "「{}」需要平台 VIP 会员或付费权益，当前账号暂未识别到有效权益{}",
                title,
                if detail.is_empty() { String::new() } else { format!("（{}）", detail) }
            ),
            BlockReason::RateLimited => format!(
                "平台接口请求过于频繁（触发风控），已暂停播放，请稍后再试{}",
                if detail.is_empty() { String::new() } else { format!("（{}）", detail) }
            ),
            BlockReason::AuthRequired => "云端登录态已失效，请重新扫码登录后再播放".to_string(),
            BlockReason::UnsupportedFormat => format!(
                "「{}」仅提供加密格式（.mgg），本地播放器暂不支持{}",
                title,
                if detail.is_empty() { String::new() } else { format!("（{}）", detail) }
            ),
            BlockReason::Network => format!(
                "网络异常，暂时无法获取「{}」的播放地址{}",
                title,
                if detail.is_empty() { String::new() } else { format!("（{}）", detail) }
            ),
            BlockReason::Cancelled => String::new(),
            BlockReason::Unknown => format!(
                "「{}」无法播放{}",
                title,
                if detail.is_empty() { String::new() } else { format!("（{}）", detail) }
            ),
        }
    }
}

/// 一次播放失败的结构化原因（可跨线程传递）
#[derive(Debug, Clone)]
pub struct PlaybackBlock {
    pub reason: BlockReason,
    /// 上游原始信息（错误码 / 接口提示），用于用户提示与日志排查
    pub detail: String,
}

impl std::fmt::Display for PlaybackBlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.detail.trim().is_empty() {
            write!(f, "{}", self.reason.label())
        } else {
            write!(f, "{}：{}", self.reason.label(), self.detail)
        }
    }
}

impl PlaybackBlock {
    pub fn new(reason: BlockReason, detail: impl Into<String>) -> Self {
        Self {
            reason,
            detail: detail.into(),
        }
    }

    pub fn copyright(detail: impl Into<String>) -> Self {
        Self::new(BlockReason::Copyright, detail)
    }

    pub fn vip(detail: impl Into<String>) -> Self {
        Self::new(BlockReason::VipRequired, detail)
    }

    pub fn rate_limited(detail: impl Into<String>) -> Self {
        Self::new(BlockReason::RateLimited, detail)
    }

    pub fn network(detail: impl Into<String>) -> Self {
        Self::new(BlockReason::Network, detail)
    }

    pub fn cancelled() -> Self {
        Self::new(BlockReason::Cancelled, String::new())
    }

    pub fn unknown(detail: impl Into<String>) -> Self {
        Self::new(BlockReason::Unknown, detail)
    }

    pub fn user_message(&self, title: &str) -> String {
        self.reason.user_message(title, &self.detail)
    }

    /// 多个候选原因里挑一个最需要用户处理的（频控/登录 > 会员 > 格式 > 版权 > 网络）
    pub fn dominant(blocks: &[PlaybackBlock]) -> Option<PlaybackBlock> {
        fn rank(reason: BlockReason) -> u8 {
            match reason {
                BlockReason::RateLimited => 0,
                BlockReason::AuthRequired => 1,
                BlockReason::VipRequired => 2,
                BlockReason::UnsupportedFormat => 3,
                BlockReason::Copyright => 4,
                BlockReason::Network => 5,
                BlockReason::Unknown => 6,
                BlockReason::Cancelled => 7,
            }
        }
        blocks
            .iter()
            .min_by_key(|b| rank(b.reason))
            .cloned()
    }
}

/// 从服务端的提示文字里识别"会员/付费"信号。
/// 只有出现明确字眼才判为会员限制，避免把版权问题误判成"你充钱不够"。
pub fn looks_like_vip(message: &str) -> bool {
    let text = message.to_lowercase();
    ["会员", "vip", "购买", "付费", "专辑付费", "特权", "试听"].iter().any(|k| text.contains(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copyright_and_vip_messages_are_distinct() {
        let copyright = PlaybackBlock::copyright("status=0").user_message("某歌");
        assert!(copyright.contains("版权"), "{}", copyright);
        assert!(copyright.contains("与你的会员身份无关"), "{}", copyright);
        assert!(!copyright.contains("需要平台 VIP 会员"), "{}", copyright);

        let vip = PlaybackBlock::vip("仅返回试听片段").user_message("某歌");
        assert!(vip.contains("需要平台 VIP 会员"), "{}", vip);
        assert!(!vip.contains("与你的会员身份无关"), "{}", vip);
    }

    #[test]
    fn rate_limit_pauses_instead_of_skipping() {
        assert!(!BlockReason::RateLimited.should_skip());
        assert!(!BlockReason::AuthRequired.should_skip());
        assert!(BlockReason::Copyright.should_skip());
        assert!(BlockReason::VipRequired.should_skip());
        assert!(BlockReason::RateLimited.cache_ttl_secs() <= 30);
        assert!(BlockReason::Copyright.cache_ttl_secs() >= 300);
        assert_eq!(BlockReason::AuthRequired.cache_ttl_secs(), 0);
    }

    #[test]
    fn vip_detection_needs_explicit_signal() {
        assert!(looks_like_vip("该歌曲需要会员购买"));
        assert!(looks_like_vip("VIP 专享"));
        assert!(!looks_like_vip("未返回播放地址"));
        assert!(!looks_like_vip("歌曲已下架"));
    }

    #[test]
    fn dominant_reason_prefers_actionable() {
        let blocks = vec![
            PlaybackBlock::copyright("status=0"),
            PlaybackBlock::rate_limited("HTTP 502"),
        ];
        assert_eq!(
            PlaybackBlock::dominant(&blocks).unwrap().reason,
            BlockReason::RateLimited
        );
        let blocks = vec![PlaybackBlock::copyright("no url"), PlaybackBlock::vip("试听")];
        assert_eq!(
            PlaybackBlock::dominant(&blocks).unwrap().reason,
            BlockReason::VipRequired
        );
    }
}
