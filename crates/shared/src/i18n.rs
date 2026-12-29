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

    /// 从**设置值**解析：`"system"` 走系统探测，其余同 [`Locale::from_code`]。
    ///
    /// 设置项 `appearance.locale` 有三档 `system` / `zh` / `en`；`system` 是新装默认
    /// （`settings::model::appearance::default_locale`），语义是「每次启动按系统界面语言」。
    pub fn from_setting(s: &str) -> Locale {
        if s == SETTING_SYSTEM {
            Locale::detect_system()
        } else {
            Locale::from_code(s)
        }
    }

    /// 探测系统界面语言；取不到就回退中文（= 引入本功能前的一贯行为）。
    ///
    /// 只落两档：系统是中文（含简 / 繁 / 港）→ [`Locale::Zh`]，其余 → [`Locale::En`]。
    /// 这不是「中英以外的语言都当英文」，而是产品只有这两套资源，非中文系统给英文
    /// 比给中文更可能被读懂；用户随时可在设置页 / 标题栏固定成任一侧。
    ///
    /// Windows 走 `kernel32!GetUserDefaultUILanguage`（当前用户的 UI 语言，受
    /// 「首选语言」列表影响，比 `GetSystemDefaultUILanguage` 更贴近用户实际看到的语言）。
    /// **不走 `windows-sys`**：0.61 的生成面里没有 Globalization 模块（`GetUserDefaultUILanguage`
    /// 零命中），为这一个函数引 `windows` crate 会多一份 windows 家族依赖 —— 项目已为
    /// 这类多版本吃过苦，故就地声明最小 FFI。
    #[cfg(windows)]
    pub fn detect_system() -> Locale {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            // LANGID（WORD）：低 10 位是 primary language id。
            fn GetUserDefaultUILanguage() -> u16;
        }
        // SAFETY: 零参数、只读当前用户 UI 语言、无内存交接，任何线程可调。
        Locale::from_langid(unsafe { GetUserDefaultUILanguage() })
    }

    /// 非 Windows：按 POSIX 约定的 `LC_ALL` / `LC_MESSAGES` / `LANG` 取语言标签。
    ///
    /// `C` / `POSIX` 表示「没有语言设置」而不是一门语言 —— 一律回退中文，
    /// 免得 CI（`LANG=C.UTF-8`）与最小容器里首次启动变英文。
    #[cfg(not(windows))]
    pub fn detect_system() -> Locale {
        for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(v) = std::env::var(key) {
                if !v.is_empty() {
                    return Locale::from_locale_tag(&v);
                }
            }
        }
        Locale::Zh
    }

    /// `LANGID` → 语言档（纯函数，便于测试；Windows 探测只产出一个 `u16`）。
    ///
    /// `0x04` 是 `LANG_CHINESE`，简 / 繁 / 港（`0x0804` / `0x0404` / `0x0C04`）的
    /// primary 位相同；组件库只有 `zh-CN` 一档中文，所以三者归一。
    ///
    /// `test` 进 cfg：映射逻辑值得在任一平台测（探测入口本身才按平台分支）。
    #[cfg(any(windows, test))]
    fn from_langid(langid: u16) -> Locale {
        match langid & 0x3FF {
            0x04 => Locale::Zh,
            _ => Locale::En,
        }
    }

    /// POSIX 语言标签（`zh_CN.UTF-8` / `en-US` / `ja_JP`）→ 语言档。
    #[cfg(any(not(windows), test))]
    fn from_locale_tag(tag: &str) -> Locale {
        let head = tag
            .split(['_', '-', '.', '@'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        match head.as_str() {
            "zh" => Locale::Zh,
            "" | "c" | "posix" => Locale::Zh,
            _ => Locale::En,
        }
    }
}

/// 设置值 `"system"`：跟随系统界面语言（新装用户的默认档）。
pub const SETTING_SYSTEM: &str = "system";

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
        && let Some(en) = EN.get(zh)
    {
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
        && let Some(en) = EN.get(zh)
    {
        return en.as_str();
    }
    zh
}

/// 词表里是否登记了这条中文原文（**与当前语言无关**）。
///
/// 用途：需要判断「这句文案在英文模式下会不会露中文」而不想切换全局语言的场合——
/// 例如按源码扫描做「包了 `tr` 却没进词表」的静态守卫（见
/// `connection_dialog::pages::tests::pages_have_no_untranslated_tr_literals`）。
pub fn is_registered(zh: &str) -> bool {
    EN.contains_key(zh)
}

/// 同 [`tr`]，但支持**带插值的句子**：`tr_fmt("已限定 {} 个库", &[&n])`。
///
/// 为什么必须有这个函数：`format!` 之后再翻译是**做不到**的——拼好的句子里带着变量值，
/// 拿它当 key 永远查不到表（旧写法 `tr_dyn(&format!("改跳失败：{msg}"))` 就是这种：
/// 看着像翻译，实际从不命中，英文界面里照旧露中文）。而 `format!` 的首参必须是字面量，
/// 也没法把 `tr()` 的返回值当格式串用。所以把**模板本身**当 key：中文模板进 `zh.json`
/// 与 `en.json`，`en.json` 的值可以按英文语序**重排占位符**（`"{} 跳"` → `"{} hops"`）。
///
/// 约定：
/// - 占位符一律写 `{}`（不用 `{0}` / `{name}`，也不带格式说明）；
/// - 只有**含自然语言词句**的句子才进词表；纯分隔符拼接（`"{} · {}"` 这类）仍用 `format!`。
///   例外是全角标点：中英标点不同（`"{}："` → `"{}: "`），这类也进词表。
/// - 占位符个数与 `args` 必须一致：测试 `template_placeholder_counts_match_between_zh_and_en`
///   守译文，`tr_fmt` 内部用 `debug_assert` 守调用点；release 下不 panic（界面文案不该让进程崩），
///   缺的参数保留 `{}` 原文、多出的参数忽略。
pub fn tr_fmt(zh: &'static str, args: &[&dyn std::fmt::Display]) -> String {
    fill(tr(zh), args)
}

/// 把 `args` 按顺序填进模板的 `{}` 槽位（[`tr_fmt`] 的实现；模板已按当前语言选好）。
fn fill(template: &str, args: &[&dyn std::fmt::Display]) -> String {
    use std::fmt::Write as _;

    let slots = template.matches("{}").count();
    debug_assert_eq!(
        slots,
        args.len(),
        "「{template}」有 {slots} 个占位符，却传了 {} 个参数",
        args.len()
    );

    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    let mut next = 0usize;
    while let Some(at) = rest.find("{}") {
        out.push_str(&rest[..at]);
        match args.get(next) {
            Some(arg) => {
                let _ = write!(out, "{arg}");
                next += 1;
            }
            // 参数不够：保留占位符原文，宁可露出 `{}` 也不要吞掉后面整句。
            None => out.push_str("{}"),
        }
        rest = &rest[at + 2..];
    }
    out.push_str(rest);
    out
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

    /// `"system"` 档：走探测；`zh` / `en` / 未知码仍走 [`Locale::from_code`]。
    ///
    /// 不钉探测结果的**具体值**（同一份代码在中文机与英文机上结论不同），只钉
    /// 「`system` 的解析结果 == 探测结果」这一条自洽关系。
    #[test]
    fn from_setting_routes_system_to_detection() {
        assert_eq!(Locale::from_setting("zh"), Locale::Zh);
        assert_eq!(Locale::from_setting("en"), Locale::En);
        // 未知码沿用 from_code 的既有约定：回退中文。
        assert_eq!(Locale::from_setting("fr"), Locale::Zh);
        assert_eq!(
            Locale::from_setting(SETTING_SYSTEM),
            Locale::detect_system()
        );
    }

    /// `LANGID` → 语言档：`0x04`（LANG_CHINESE）全归一，其余落英文。
    ///
    /// 三个中文 LANGID 都要覆盖：`0x0804` 简中 / `0x0404` 繁中 / `0x0C04` 港繁，
    /// 它们只在 sublanguage 位不同（`& 0x3FF` 后同值）。若哪天有人把掩码改坏，
    /// 港台系统会突然显示英文。
    #[test]
    fn langid_maps_chinese_subtags_to_zh() {
        for langid in [0x0804u16, 0x0404, 0x0C04, 0x0004] {
            assert_eq!(
                Locale::from_langid(langid),
                Locale::Zh,
                "LANGID {langid:#06x}"
            );
        }
        for langid in [0x0409u16, 0x0411, 0x0412, 0x0407] {
            assert_eq!(
                Locale::from_langid(langid),
                Locale::En,
                "LANGID {langid:#06x}"
            );
        }
    }

    /// POSIX 语言标签 → 语言档；`C` / `POSIX` / 空串 = 「没设语言」→ 回退中文。
    #[test]
    fn posix_locale_tag_maps_to_locale() {
        for tag in ["zh_CN.UTF-8", "zh", "zh-TW", "zh_HK@variant"] {
            assert_eq!(Locale::from_locale_tag(tag), Locale::Zh, "{tag}");
        }
        for tag in ["en_US.UTF-8", "en", "en-GB", "ja_JP.UTF-8", "de_DE"] {
            assert_eq!(Locale::from_locale_tag(tag), Locale::En, "{tag}");
        }
        // 不是语言的标签不该把首启推到英文（CI 就是 `LANG=C.UTF-8`）。
        for tag in ["", "C", "C.UTF-8", "POSIX"] {
            assert_eq!(Locale::from_locale_tag(tag), Locale::Zh, "{tag}");
        }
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

    /// 占位符模板：中文按原样填，英文用译文模板填；未登记模板回退中文模板（不丢参数）。
    #[test]
    fn tr_fmt_fills_slots_in_both_locales() {
        let _guard = LOCALE_TEST_LOCK.lock().unwrap();
        set_locale(Locale::Zh);
        assert_eq!(tr_fmt("已限定 {} 个库", &[&2]), "已限定 2 个库");
        assert_eq!(
            tr_fmt("未登记的模板 {} 与 {}", &[&1, &"a"]),
            "未登记的模板 1 与 a"
        );

        set_locale(Locale::En);
        assert_eq!(
            tr_fmt("已限定 {} 个库", &[&2]),
            "Restricted to 2 database(s)"
        );
        // 未登记：回退中文模板，但参数照样填进去（不是原样吐出 `{}`）。
        assert_eq!(
            tr_fmt("未登记的模板 {} 与 {}", &[&1, &"a"]),
            "未登记的模板 1 与 a"
        );
        set_locale(Locale::Zh);
    }

    /// 两个参数按**位置**对应，不按字面值猜：同值两参必须各占一个槽位。
    #[test]
    fn tr_fmt_substitutes_by_position_not_by_value() {
        let _guard = LOCALE_TEST_LOCK.lock().unwrap();
        set_locale(Locale::Zh);
        assert_eq!(
            tr_fmt("{} 与 {}", &[&"同一句", &"同一句"]),
            "同一句 与 同一句"
        );
    }

    /// 译文的占位符个数必须与中文模板一致：少一个就是英文界面里少一段信息，
    /// 多一个就是露出一个没被填的 `{}`。这条用例把整张表扫一遍。
    #[test]
    fn template_placeholder_counts_match_between_zh_and_en() {
        let zh = &*ZH;
        let en = &*EN;
        let mut bad = Vec::new();
        for (key, translated) in en.iter() {
            if !key.contains("{}") && !translated.contains("{}") {
                continue;
            }
            let want = key.matches("{}").count();
            let got = translated.matches("{}").count();
            if want != got {
                bad.push(format!(
                    "{key} → {translated}（zh {want} 个 / en {got} 个）"
                ));
            }
            // 源语言基线：模板键在 zh 里必须键值相同（键就是中文原文）。
            if zh.get(key).map(|v| v != key).unwrap_or(true) {
                bad.push(format!("{key} 在 zh.json 里不是「键=值」"));
            }
        }
        assert!(bad.is_empty(), "占位符不一致：\n{}", bad.join("\n"));
    }
}
