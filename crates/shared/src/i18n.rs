//! 界面国际化：中英双语资源层（目录化资源文件）。
//!
//! 资源：
//! - `crates/shared/locales/zh.json`：源语言资源（键=中文原文，值=中文原文，翻译基线）；
//! - `crates/shared/locales/en.json`：英文翻译（键=中文原文，值=英文）。
//!   编译期 `include_str!` 嵌入（零运行时 IO、无部署资源缺失风险）；首次 `tr()` 查表时
//!   惰性解析一次（`once_cell::sync::Lazy`），表本身是 `'static`，`tr()` 返回 `&'static str`。
//!   键值用自有 `String`（不借用嵌入文本）：serde_json 的借用解析要求字符串内无转义，
//!   而词表里确有含反斜杠的正则提示文案。
//!
//! 约定（design-guides §Internationalization）：
//! - **中文原文是 key**（项目界面语言，stable intent 的过渡形态；改动最小——字符串就地包 `tr(...)`）；
//! - 英文为翻译；`tr()` 按当前 [`Locale`] 查表，未登记词回退中文原文；
//! - 写每个语言，不翻译其形状：英文词序 / 句法独立定，不逐字对译；
//! - 复用的同一词（如“保存”）全仓同译，保持产品词汇表一致。
//!
//! 维护流程：新增界面文案 = 改 `tr("中文原文")` 调用 + **同时**在 `zh.json` / `en.json`
//! 各加一行；测试 `translation_zh_en_keys_are_aligned` 保证两文件键集合一致（漏译/误植即失败）。
//!
//! Locale 全局切换（`set_locale`）由设置页 `appearance.locale` 的 effect 驱动；
//! 不依赖 gpui（本 crate 是纯 Rust 基础层），跨线程安全。

use once_cell::sync::Lazy;
use std::collections::HashMap;

/// 界面语言。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Locale {
    /// 简体中文（默认）
    #[default]
    Zh,
    /// 英语
    En,
}

impl Locale {
    /// 设置存储码（`appearance.locale` 取值）。
    pub fn code(self) -> &'static str {
        match self {
            Locale::Zh => "zh",
            Locale::En => "en",
        }
    }

    /// 从设置存储码解析（未知值回退中文）。
    pub fn from_code(s: &str) -> Locale {
        match s {
            "en" => Locale::En,
            _ => Locale::Zh,
        }
    }

    /// 组件库（`gpui-kit` 内的 rust-i18n）认的语言码。
    ///
    /// 与 [`Locale::code`] 分开是必须的：存储码是 `zh` / `en`，而组件库
    /// `locales/ui.yml` 的语言块是 **`zh-CN`** —— 直接把 `zh` 透传过去命中不到，
    /// rust-i18n 会静默回退到 `en`（组件内置文案仍是英文，且不报错）。
    pub fn component_code(self) -> &'static str {
        match self {
            Locale::Zh => "zh-CN",
            Locale::En => "en",
        }
    }
}

use std::sync::atomic::{AtomicU8, Ordering};

/// 当前语言（0 = Zh，1 = En）。
static LOCALE: AtomicU8 = AtomicU8::new(0);

/// 设置当前语言（设置页 `appearance.locale` effect 调用）。
pub fn set_locale(l: Locale) {
    LOCALE.store(l as u8, Ordering::Relaxed);
}

/// 当前语言。
pub fn current() -> Locale {
    match LOCALE.load(Ordering::Relaxed) {
        1 => Locale::En,
        _ => Locale::Zh,
    }
}

/// 编译期嵌入的语言资源（目录化：`crates/shared/locales/`）。
const EN_JSON: &str = include_str!("../locales/en.json");
/// 源语言资源（中文原文集合，完整性校验基线；仅测试用）。
#[cfg(test)]
const ZH_JSON: &str = include_str!("../locales/zh.json");

/// 英文翻译表（中文原文 → 英文）。惰性解析一次，表本身是 `'static`，
/// `tr()` 返回值仍是 `&'static str`（从表里 `as_str()` 借出），调用点零改动。
///
/// 键值用 `String` 而不是 `&'static str`：serde_json 直接借用要求字符串里**没有转义**，
/// 而词表里确有含反斜杠的文案（正则提示写 `\\d+`）。改用自有 `String` 后，转义文案也能进表；
/// 代价是一次性堆分配 1661 条键值（启动各一次，可忽略）。
static EN: Lazy<HashMap<String, String>> = Lazy::new(|| {
    serde_json::from_str(EN_JSON).expect("en.json 必须是合法 JSON 键值对象（键=中文原文，值=英文）")
});

/// 源语言资源（中文原文集合，完整性校验基线；仅测试用）。
#[cfg(test)]
static ZH: Lazy<HashMap<String, String>> = Lazy::new(|| {
    serde_json::from_str(ZH_JSON).expect("zh.json 必须是合法 JSON 键值对象（键=值=中文原文）")
});

/// 取当前语言下的文案：`tr("数据源")`。
///
/// 中文原文即 key；英文模式下查表，未登记项回退中文。UI 文案都是字面量，
/// 故签名要求 `&'static str`（避免泄漏非静态输入）。
pub fn tr(zh: &'static str) -> &'static str {
    if current() == Locale::En
        && let Some(en) = EN.get(zh) {
            return en.as_str();
        }
    zh
}

/// 同 [`tr`]，但允许非 `'static` 的键（结构体里存的 `String`）。
///
/// 用途：模型 / 缓存里存的是**中文原文**（那里不能 `tr`，否则语言会被冻结在构造时），
/// 到渲染出口再翻译：`Text::new(tr_dyn(&row.label))`。
///
/// 返回值生命周期取入参：En 模式下未登记项与中文模式都原样返回入参，命中则返回表里的
/// `'static` 值（`'static` 满足任何入参生命周期）。
pub fn tr_dyn(zh: &str) -> &str {
    if current() == Locale::En
        && let Some(en) = EN.get(zh) {
            return en.as_str();
        }
    zh
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `LOCALE` 是进程级全局：任何读写它的测试必须持锁，避免并行线程互相抢占
    /// （set 与断言之间被另一测试改写 → 偶发断言失败）。表（ZH/EN）只读无需锁。
    static LOCALE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn locale_code_roundtrip() {
        let _guard = LOCALE_TEST_LOCK.lock().unwrap();
        assert_eq!(Locale::Zh.code(), "zh");
        assert_eq!(Locale::En.code(), "en");
        assert_eq!(Locale::from_code("zh"), Locale::Zh);
        assert_eq!(Locale::from_code("en"), Locale::En);
        assert_eq!(Locale::from_code("unknown"), Locale::Zh);
    }

    #[test]
    fn tr_zh_returns_original() {
        let _guard = LOCALE_TEST_LOCK.lock().unwrap();
        set_locale(Locale::Zh);
        assert_eq!(tr("数据源"), "数据源");
        assert_eq!(tr("未登记词"), "未登记词");
    }

    #[test]
    fn tr_en_resolves_registered() {
        let _guard = LOCALE_TEST_LOCK.lock().unwrap();
        set_locale(Locale::En);
        assert_eq!(tr("数据源"), "Data Sources");
        assert_eq!(tr("保存"), "Save");
        // 未登记回退中文
        assert_eq!(tr("未登记词"), "未登记词");
    }

    #[test]
    fn locale_switch_is_global() {
        let _guard = LOCALE_TEST_LOCK.lock().unwrap();
        set_locale(Locale::Zh);
        assert_eq!(current(), Locale::Zh);
        set_locale(Locale::En);
        assert_eq!(current(), Locale::En);
    }

    /// 存储码 ≠ 组件库语言码：`appearance.locale` 存 `zh`，而组件库 `ui.yml` 的语言块是
    /// `zh-CN`。谁把 `code()` 直接透传给 rust-i18n，组件文案就会静默回退英文——这条钉住映射。
    #[test]
    fn component_locale_code_differs_from_storage_code() {
        assert_eq!(Locale::Zh.code(), "zh");
        assert_eq!(Locale::Zh.component_code(), "zh-CN");
        assert_ne!(Locale::Zh.code(), Locale::Zh.component_code());
        assert_eq!(Locale::En.code(), "en");
        assert_eq!(Locale::En.component_code(), "en");
    }

    /// 目录化完整性：zh / en 键集合完全一致（漏译、误植键、多余键都会让本测试失败）。
    /// 资源文件本身合法（`Lazy` 已成功解析）由访问 `&*ZH` / `&*EN` 触发断言。
    #[test]
    fn translation_zh_en_keys_are_aligned() {
        let zh = &*ZH;
        let en = &*EN;
        let missing_in_en: Vec<_> = zh.keys().filter(|k| !en.contains_key(*k)).collect();
        let extra_in_en: Vec<_> = en.keys().filter(|k| !zh.contains_key(*k)).collect();
        assert!(
            missing_in_en.is_empty(),
            "en 缺失翻译键: {:?}",
            missing_in_en
        );
        assert!(
            extra_in_en.is_empty(),
            "en 含 zh 没有的键: {:?}",
            extra_in_en
        );
    }

    /// 新增数据源模块的标签必须有英文译文：`tr` 未登记时**静默回退中文原文**，
    /// 所以「英文界面里夹中文」不会报错、只会被看见——这条用例把它钉住。
    #[test]
    fn connection_dialog_labels_are_localized() {
        let _guard = LOCALE_TEST_LOCK.lock().unwrap();
        set_locale(Locale::En);
        for key in [
            "常规",
            "网络",
            "高级",
            "全局",
            "安装驱动",
            "能力（只读）",
            "驱动属性",
            "从剪贴板导入 URI",
            "请先选择项目（作用域为「仅项目」）",
            // 2026-12-08（编辑态左树 i18n 刀）：左树节点标签 / 副标题 + 过滤器行的档位标签。
            // `tr` 未登记时静默回退中文，所以这里逐个钉住——少一条就是英文界面里露一句中文。
            "连接设置",
            "网络通道",
            "会话初始化",
            "元数据",
            "错误和超时",
            "断链",
            "直连",
            "未设置",
            "数据库",
            "架构",
            "表 / 视图",
            "列",
            "面板级",
            "缺失",
        ] {
            assert_ne!(tr(key), key, "英文模式下「{key}」回退成了中文原文");
        }
        set_locale(Locale::Zh);
    }

    /// 目录化资源在 En 模式下被 `tr()` 实际使用（防静态表时代遗留）。
    #[test]
    fn tr_uses_directory_resources() {
        let _guard = LOCALE_TEST_LOCK.lock().unwrap();
        set_locale(Locale::En);
        // 抽样验证：资源层来自 locales/en.json（非内嵌表）。
        assert_eq!(tr("连接"), "Connection");
        assert_eq!(tr("测试连接"), "Test Connection");
        set_locale(Locale::Zh);
    }

    /// `tr_dyn` 与 `tr` 同表：静态字面量与 `String` 键结果一致；未登记项回退入参。
    #[test]
    fn tr_dyn_matches_tr() {
        let _guard = LOCALE_TEST_LOCK.lock().unwrap();
        set_locale(Locale::En);
        let owned = String::from("数据源");
        assert_eq!(tr_dyn(&owned), "Data Sources");
        assert_eq!(tr_dyn("数据源"), tr("数据源"));
        assert_eq!(tr_dyn(&String::from("未登记词")), "未登记词");
        set_locale(Locale::Zh);
        assert_eq!(tr_dyn(&owned), "数据源");
    }
}
