// 责任: 执行通道的可用性展示——三档能不能选、菜单/状态栏怎么说，纯逻辑（不碰 GPUI、不连库）。
//
// 与 `editor_model::channel::ExecChannel` 的分工：
//   - 枚举与能力边界（网格写回 / 事务）在 exec-channel，**只有一份**；
//   - 本文件回答"此刻这三档能不能选、为什么不能选"（宿主注入的快照）。
//
// 口径：
//   - SQL 语句**不做类型前置拦截**：分析档里的本地写合法，外部源只读由引擎/驱动报错。
//   - 源库档**永远可切**：切通道是"声明执行发往哪一档"，不是执行本身。连接没起来时只提示、
//     不置灰——否则用户会被锁在联邦档里回不来。
//   - `本地加速 / 联邦` 是否可用**不猜**：宿主没接通道能力时如实是"尚未接入"，不是可用。

use editor_model::channel::ExecChannel;

/// 一个通道的可用性（门控结果）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelAvailability {
    pub available: bool,
    /// 不可用的原因（菜单置灰时缀在行尾）——可用时是 `None`
    pub reason: Option<String>,
}

impl ChannelAvailability {
    pub fn ok() -> Self {
        Self {
            available: true,
            reason: None,
        }
    }

    pub fn blocked(reason: impl Into<String>) -> Self {
        Self {
            available: false,
            reason: Some(reason.into()),
        }
    }
}

impl Default for ChannelAvailability {
    /// 宿主还没接通道能力时的诚实状态
    fn default() -> Self {
        Self::blocked("尚未接入")
    }
}

/// 「本地加速 / 联邦」两档的门控结果（源库档的可用性看连接是否已建立）
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChannelAvailabilitySet {
    pub accelerated: ChannelAvailability,
    pub federated: ChannelAvailability,
}

impl ChannelAvailabilitySet {
    pub fn blocked(reason: impl Into<String>) -> Self {
        let reason = reason.into();
        Self {
            accelerated: ChannelAvailability::blocked(reason.clone()),
            federated: ChannelAvailability::blocked(reason),
        }
    }

    pub fn for_channel(&self, channel: ExecChannel) -> ChannelAvailability {
        match channel {
            // 源库档由"连接是否已建立"决定，这里不替它回答
            ExecChannel::Source => ChannelAvailability::ok(),
            ExecChannel::Accelerated => self.accelerated.clone(),
            ExecChannel::Federated => self.federated.clone(),
        }
    }
}

/// 通道菜单里的一项
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelMenuItem {
    /// 菜单上的文案：**只有档名**（不可选的档靠 `PopupMenuItem::disabled` 表达——
    /// 用户裁决：三档的括号说明不要摆在菜单上，`PopupMenuItem` 也没有悬停位去承载它）
    pub label: String,
    pub channel: ExecChannel,
    pub available: bool,
    /// 不可用原因。不进菜单行文案，由工具栏当前档的 tooltip 承载。
    pub reason: Option<String>,
    /// 是不是当前选中的通道（菜单里打勾）
    pub current: bool,
}

/// 生成「执行位置 ▾」的菜单项（纯函数：哪项能点都在这儿定）
///
/// `_connected` 只是把宿主的事实带进来（源库档永远可切：连接没起来只是执行时提示，
/// 不在这里置灰，否则用户会被锁在联邦档里回不来），菜单本身不再消费它。
pub fn menu_items(
    current: ExecChannel,
    _connected: bool,
    availability: &ChannelAvailabilitySet,
) -> Vec<ChannelMenuItem> {
    ExecChannel::ALL
        .into_iter()
        .map(|channel| {
            let item_availability = availability.for_channel(channel);
            let available = match channel {
                ExecChannel::Source => true,
                _ => item_availability.available,
            };
            let reason = match channel {
                ExecChannel::Source => None,
                _ => item_availability.reason.filter(|_| !available),
            };
            ChannelMenuItem {
                label: channel.label().to_string(),
                channel,
                available,
                reason,
                current: channel == current,
            }
        })
        .collect()
}

/// 状态栏那一段文案（`通道 源库`）
///
/// 非源库档带上**外部源只读**提示（挂进来的源库不能写；本地 `rds_tmp` / 项目库可写，
/// 引擎报错为准）；不写"快照"——加速档读的也是实时数据。
pub fn status_text(channel: ExecChannel) -> String {
    if channel.runs_locally() {
        format!("通道 {}（外部源只读）", channel.label())
    } else {
        format!("通道 {}", channel.label())
    }
}

/// 切通道后的那一行提示（"旧结果来自 <旧通道>"）
pub fn stale_notice(result_channel: ExecChannel, current: ExecChannel) -> String {
    format!(
        "通道已切换，旧结果来自{}（重新执行即取{}数据）",
        result_channel.label(),
        current.label()
    )
}

/// 「重新挂载源库」菜单项的文案（只在本地跑的通道上存在）
///
/// 不是执行位置的一档，而是那一档上的维护动作：源库新建的表要重挂才看得见。
/// 源库档返回 `None`（摆一个按了没用的项就是噪音）。
pub fn refresh_item_label(current: ExecChannel) -> Option<&'static str> {
    current
        .runs_locally()
        .then_some("重新挂载源库（刷新表清单）")
}

