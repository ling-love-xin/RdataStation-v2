//! PG 的**二进制 wire 格式** → 展示文本（`postgres-types` 没给解码器的那几类）。
//!
//! ## 为什么自己解
//!
//! `postgres-types` 0.2.x **没有任何 decimal feature**（`NUMERIC` 没有 `FromSql`），
//! `INTERVAL` 也一样没有；`inet` / `point` 在 `postgres-protocol` 里有解码器但没接到
//! `FromSql` 上。结果是 Official 那个 PG 驱动把这些列一律交成 **NULL**（真机实测：
//! 金额、时间间隔、网络地址、几何点全变空白格），而 sqlx 那个驱动有 `BigDecimal` 与
//! `PgInterval` —— 同一个库的两个驱动行为不一致。
//!
//! 于是按协议文档自己解（字节一律**大端**）。格式对齐 **PG 自己的文本输出**：
//! `SELECT 1.50::numeric` 在 psql 里打出什么，这里就出什么，这样两个驱动在界面上
//! 看到同一口径。
//!
//! | 类型 | wire 布局 | 出处 |
//! | --- | --- | --- |
//! | `NUMERIC` | `ndigits i16, weight i16, sign u16, dscale i16, digits[i16; ndigits]` | PG 文档 §8.1「numeric 的内部格式」 |
//! | `INTERVAL` | `microseconds i64, days i32, months i32` | `postgres-protocol` 的 `interval`（0.6.12 只有 `interval_to_sql`） |
//! | `INET` / `CIDR` | `family u8, netmask u8, is_cidr u8, len u8, addr[len]` | `postgres-protocol-0.6.12/src/types/mod.rs::inet_from_sql`（family：2=IPv4、3=IPv6） |
//! | `POINT` | `x f64, y f64` | 同文件 `point_from_sql` |
//!
//! ## 为什么也接 sqlx 那一侧
//!
//! sqlx 对 `inet` / `point` **没有**解码器（`ipnetwork` feature 才管 `inet`，还要多一个
//! 依赖；`point` 完全没有），而字节格式是同一套 —— 解析写在这里一份，两个驱动共用，
//! 免得「同一个库两个驱动、两套格式化」。
//!
//! 本模块只出**纯函数**（`&[u8]` → `Result<String, String>`），不碰任何客户端库类型：
//! 把它们挂到 `FromSql` / `sqlx::Decode` 上的那层包装在内核
//! `crates/driver/src/native/pg_wire.rs`，插件（`tools/plugin-drivers/sqlx-rust`）
//! 直接调这里的函数。这样「解字节」这件事全仓只有一份。
//!
//! ## 格式口径（与 PG 文本输出对齐，逐条都有真机断言）
//!
//! * `NUMERIC`：按 `dscale` 出小数位（`1234.56` 就是 `1234.56`，不补成 `1234.5600`）；
//!   `NaN` / `Infinity` / `-Infinity` 按 PG 的写法。**注**：sqlx 那条路走
//!   `BigDecimal::to_string()`，标度会多带（它按 base-10000 分组拼），两条路的值相等、
//!   写法可能差尾零 —— 真机用例各按各的口径断言。
//! * `INTERVAL`：`N year(s)` / `N mon(s)` / `N day(s)` + `HH:MM:SS[.ffffff]`，各段自带符号
//!   （PG 会在时间前补 `+`，我们不打；对混合符号的区间两者文字略不同、值相同）。
//! * `INET`：`addr/netmask`，netmask 是满位（IPv4 的 32 / IPv6 的 128）且不是 `cidr` 时
//!   只打地址（与 `inet_out` 一致）。
//! * `POINT`：`(x,y)`。

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// `NUMERIC`：base-10000 的数字串 → 十进制文本（按 `dscale` 定小数位）。
///
/// 布局：`ndigits i16, weight i16, sign u16, dscale i16, digits[i16; ndigits]`。
/// `sign`：`0x0000` 正 / `0x4000` 负 / `0xC000` NaN / `0xD000` +Inf / `0xF000` -Inf。
/// `weight` 是**最高有效组**的十进制权（组 = 4 位）。
pub fn numeric_to_text(bytes: &[u8]) -> Result<String, String> {
    let need = |n: usize| -> Result<(), String> {
        (bytes.len() >= n)
            .then_some(())
            .ok_or_else(|| format!("NUMERIC 的字节数不对：{} < {n}", bytes.len()))
    };
    need(8)?;
    let ndigits = i16::from_be_bytes([bytes[0], bytes[1]]);
    let weight = i16::from_be_bytes([bytes[2], bytes[3]]);
    let sign = u16::from_be_bytes([bytes[4], bytes[5]]);
    let dscale = i16::from_be_bytes([bytes[6], bytes[7]]);
    if ndigits < 0 || dscale < 0 {
        return Err(format!(
            "NUMERIC 的头部不合理：ndigits={ndigits} dscale={dscale}"
        ));
    }
    need(8 + ndigits as usize * 2)?;

    match sign {
        0xC000 => return Ok("NaN".to_string()),
        0xD000 => return Ok("Infinity".to_string()),
        0xF000 => return Ok("-Infinity".to_string()),
        _ => {}
    }

    // digits[i] 的位权是 10000^(weight - i)（数组最高位在前）
    let digits: Vec<i32> = (0..ndigits as usize)
        .map(|i| {
            let at = 8 + i * 2;
            i16::from_be_bytes([bytes[at], bytes[at + 1]]) as i32
        })
        .collect();
    for d in &digits {
        if !(0..10_000).contains(d) {
            return Err(format!("NUMERIC 的组超出 0..10000：{d}"));
        }
    }

    // 整数部分：位权 >= 0 的组（最高组不补零，其余补足 4 位）；weight < 0 说明整数值是 0
    let mut text = String::new();
    if sign == 0x4000 {
        text.push('-');
    }
    if weight >= 0 {
        for i in 0..=weight as usize {
            let group = digits.get(i).copied().unwrap_or(0);
            if i == 0 {
                text.push_str(&group.to_string());
            } else {
                text.push_str(&format!("{group:04}"));
            }
        }
    } else {
        text.push('0');
    }

    // 小数部分：按 dscale 出位数。
    //
    // 第 (k+1) 个**小数**组的指数是 -(k+1)，在数组里的下标是 `weight + k + 1`；下标为负
    // 说明这一组前面还隔着整组零（0.000001 的最高组在 -2 上），补 `0000`；最后一组只取
    // `dscale` 需要的几位（1234.56 的 dscale=2，最后一组 5600 只取 "56"）。
    let dscale = dscale as usize;
    if dscale > 0 {
        text.push('.');
        let groups = dscale.div_ceil(4);
        for k in 0..groups {
            let idx = weight as i32 + k as i32 + 1;
            let group = if idx < 0 {
                0
            } else {
                digits.get(idx as usize).copied().unwrap_or(0)
            };
            let rendered = format!("{group:04}");
            let take = if k + 1 == groups { dscale - k * 4 } else { 4 };
            text.push_str(&rendered[..take]);
        }
    }
    Ok(text)
}

/// `INTERVAL`：`microseconds i64, days i32, months i32` → PG 风格文本。
pub fn interval_to_text(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() < 16 {
        return Err(format!("INTERVAL 的字节数不对：{} < 16", bytes.len()));
    }
    let micros = i64::from_be_bytes(bytes[0..8].try_into().expect("8 字节"));
    let days = i32::from_be_bytes(bytes[8..12].try_into().expect("4 字节"));
    let months = i32::from_be_bytes(bytes[12..16].try_into().expect("4 字节"));
    Ok(interval_parts_to_text(months, days, micros))
}

/// 区间文本：`months` / `days` / `microseconds` 三个分量 → PG 风格。
///
/// 抽出来是因为 **sqlx 侧有现成的 `PgInterval`**（也是这三个字段），两条路共用一份格式化，
/// 免得同一个库的两个驱动打出两种写法。
pub fn interval_parts_to_text(months: i32, days: i32, micros: i64) -> String {
    let mut parts: Vec<String> = Vec::new();
    let years = months / 12;
    let mons = months % 12;
    if years != 0 {
        parts.push(format!(
            "{years} year{}",
            if years.abs() == 1 { "" } else { "s" }
        ));
    }
    if mons != 0 {
        parts.push(format!(
            "{mons} mon{}",
            if mons.abs() == 1 { "" } else { "s" }
        ));
    }
    if days != 0 {
        parts.push(format!(
            "{days} day{}",
            if days.abs() == 1 { "" } else { "s" }
        ));
    }

    let negative = micros < 0;
    let abs = micros.unsigned_abs();
    let (secs, micro) = (abs / 1_000_000, abs % 1_000_000);
    let (hours, minutes, seconds) = (secs / 3600, (secs / 60) % 60, secs % 60);
    let mut time = format!(
        "{}{hours:02}:{minutes:02}:{seconds:02}",
        if negative { "-" } else { "" }
    );
    if micro > 0 {
        let frac = format!("{micro:06}");
        time.push('.');
        time.push_str(frac.trim_end_matches('0'));
    }
    if micros != 0 || parts.is_empty() {
        parts.push(time);
    }
    parts.join(" ")
}

/// PG 的数组字面量：`{a,b}`；元素含分隔符 / 引号 / 反斜杠时按 PG 的规矩加双引号并转义。
///
/// 为什么不是简单 `format!("{:?}")`：`text[]` 的元素可以含逗号，不加引号就再也分不回来。
pub fn array_literal(items: impl IntoIterator<Item = String>) -> String {
    let rendered: Vec<String> = items
        .into_iter()
        .map(|item| {
            let needs_quotes = item.is_empty()
                || item
                    .chars()
                    .any(|c| matches!(c, ',' | '{' | '}' | '"' | '\\') || c.is_whitespace())
                || item.eq_ignore_ascii_case("null");
            if needs_quotes {
                format!("\"{}\"", item.replace('\\', "\\\\").replace('"', "\\\""))
            } else {
                item
            }
        })
        .collect();
    format!("{{{}}}", rendered.join(","))
}

/// `INET` / `CIDR`：`family u8, netmask u8, is_cidr u8, len u8, addr[len]` → `addr/netmask`。
pub fn inet_to_text(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() < 4 {
        return Err(format!("INET 的字节数不对：{} < 4", bytes.len()));
    }
    let (family, netmask, is_cidr, len) = (bytes[0], bytes[1], bytes[2] != 0, bytes[3] as usize);
    if bytes.len() < 4 + len {
        return Err(format!(
            "INET 的地址长度与字节数不符：{len} + 4 > {}",
            bytes.len()
        ));
    }
    let addr: IpAddr = match family {
        2 => {
            if len != 4 {
                return Err(format!("IPv4 的地址长度应为 4，实际 {len}"));
            }
            IpAddr::V4(Ipv4Addr::from(
                <[u8; 4]>::try_from(&bytes[4..8]).expect("4 字节"),
            ))
        }
        3 => {
            if len != 16 {
                return Err(format!("IPv6 的地址长度应为 16，实际 {len}"));
            }
            IpAddr::V6(Ipv6Addr::from(
                <[u8; 16]>::try_from(&bytes[4..20]).expect("16 字节"),
            ))
        }
        other => return Err(format!("未知的地址族：{other}")),
    };
    let full = match addr {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    };
    Ok(if is_cidr || netmask != full {
        format!("{addr}/{netmask}")
    } else {
        addr.to_string()
    })
}

/// `POINT`：`x f64, y f64` → `(x,y)`。
pub fn point_to_text(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() < 16 {
        return Err(format!("POINT 的字节数不对：{} < 16", bytes.len()));
    }
    let x = f64::from_be_bytes(bytes[0..8].try_into().expect("8 字节"));
    let y = f64::from_be_bytes(bytes[8..16].try_into().expect("8 字节"));
    Ok(format!("({x},{y})"))
}

/// `TIMETZ`：`microseconds i64（自午夜）, zone i32（秒，**西为正**）`
/// → `HH:MM:SS[.ffffff]±HH:MM[:SS]`（与 PG 的 `timetz_out` 同写法）。
///
/// B4e 真机实测：`'12:34:56+08'::timetz` 在官方驱动里取回 `Null` —— 因为没有解码器。
pub fn timetz_to_text(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() < 12 {
        return Err(format!("TIMETZ 的字节数不对：{} < 12", bytes.len()));
    }
    let micros = i64::from_be_bytes(bytes[0..8].try_into().expect("8 字节"));
    let zone = i32::from_be_bytes(bytes[8..12].try_into().expect("4 字节"));

    let abs = micros.unsigned_abs();
    let (secs, micro) = (abs / 1_000_000, abs % 1_000_000);
    let (h, m, s) = (secs / 3600, (secs / 60) % 60, secs % 60);
    let mut text = format!(
        "{}{h:02}:{m:02}:{s:02}",
        if micros < 0 { "-" } else { "" }
    );
    if micro > 0 {
        text.push('.');
        text.push_str(format!("{micro:06}").trim_end_matches('0'));
    }

    // PG 的 `zone` 是「UTC 以西的秒数」，所以东八区是 -28800；对外打 +08。
    //
    // 写法按 PG 的 `EncodeTimeZone`：分秒都为 0 只打小时（`+08`），分非 0 打 `+08:05`，
    // 秒非 0 才打三段（历史时区有秒偏移）。
    let offset = -i64::from(zone);
    let abs = offset.unsigned_abs();
    let (oh, om, os) = (abs / 3600, (abs / 60) % 60, abs % 60);
    text.push(if offset < 0 { '-' } else { '+' });
    text.push_str(&format!("{oh:02}"));
    if om != 0 || os != 0 {
        text.push_str(&format!(":{om:02}"));
    }
    if os != 0 {
        text.push_str(&format!(":{os:02}"));
    }
    Ok(text)
}

/// `MONEY`：`int64`（最小货币单位的百分数）→ `1234.56`（不带货币符号）。
///
/// 小数位按 PG 编译期 `lc_monetary` 的默认 **2 位**；非 2 位的构建（少数 locale）
/// 会偏一个量级 —— 这是已知限制，写在这里而不是让它悄悄发生。
pub fn money_to_text(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() < 8 {
        return Err(format!("MONEY 的字节数不对：{} < 8", bytes.len()));
    }
    let raw = i64::from_be_bytes(bytes[0..8].try_into().expect("8 字节"));
    let abs = raw.unsigned_abs();
    let (int_part, frac) = (abs / 100, abs % 100);
    Ok(format!(
        "{}{int_part}.{frac:02}",
        if raw < 0 { "-" } else { "" }
    ))
}

/// `BIT` / `VARBIT`：`len i32（位数）` + 位数据（每字节 MSB 优先）→ `1010`。
pub fn bit_to_text(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() < 4 {
        return Err(format!("BIT 的字节数不对：{} < 4", bytes.len()));
    }
    let bits = i32::from_be_bytes(bytes[0..4].try_into().expect("4 字节"));
    if bits < 0 {
        return Err(format!("BIT 的位数是负数：{bits}"));
    }
    let bits = bits as usize;
    let body = &bytes[4..];
    let need = (bits + 7) / 8;
    if body.len() < need {
        return Err(format!(
            "BIT 的位数据不足：{bits} 位需要 {need} 字节，实际 {}",
            body.len()
        ));
    }
    let mut out = String::with_capacity(bits);
    for i in 0..bits {
        let byte = body[i / 8];
        let bit = (byte >> (7 - (i % 8))) & 1;
        out.push(if bit == 1 { '1' } else { '0' });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // 下面这些字节按协议文档**手工拼**（大端），用来钉住解析本身；
    // 「真库真值」那一半在 `crates/engine/tests/type_decode_fidelity.rs`（需要端点）。

    /// `ndigits, weight, sign, dscale, digits…`
    fn numeric_bytes(weight: i16, sign: u16, dscale: i16, digits: &[i16]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(digits.len() as i16).to_be_bytes());
        out.extend_from_slice(&weight.to_be_bytes());
        out.extend_from_slice(&sign.to_be_bytes());
        out.extend_from_slice(&dscale.to_be_bytes());
        for d in digits {
            out.extend_from_slice(&d.to_be_bytes());
        }
        out
    }

    #[test]
    fn numeric_decodes_base_10000_groups() {
        // 1234.56 → 组 [1234, 5600]，weight 0，dscale 2
        assert_eq!(
            numeric_to_text(&numeric_bytes(0, 0x0000, 2, &[1234, 5600])).unwrap(),
            "1234.56"
        );
        // -0.001 → 组 [10]，weight -1，dscale 3
        assert_eq!(
            numeric_to_text(&numeric_bytes(-1, 0x4000, 3, &[10])).unwrap(),
            "-0.001"
        );
        // 0 → 无组，dscale 2
        assert_eq!(
            numeric_to_text(&numeric_bytes(0, 0x0000, 2, &[])).unwrap(),
            "0.00"
        );
        // 整数：123456789012345678 → 组 [12, 3456, 7890, 1234, 5678]（最高组不补零）
        assert_eq!(
            numeric_to_text(&numeric_bytes(4, 0x0000, 0, &[12, 3456, 7890, 1234, 5678])).unwrap(),
            "123456789012345678"
        );
        // 大数带小数：100000.0001 → 组 [10, 0, 1]，weight 1，dscale 4
        assert_eq!(
            numeric_to_text(&numeric_bytes(1, 0x0000, 4, &[10, 0, 1])).unwrap(),
            "100000.0001"
        );
        // 中段的 0 要补成 4 位
        assert_eq!(
            numeric_to_text(&numeric_bytes(2, 0x0000, 0, &[1, 0, 0])).unwrap(),
            "100000000"
        );
        // 小数前导零要整组补齐：1e-6（最高组在 -2 上，前面空了一整组）
        assert_eq!(
            numeric_to_text(&numeric_bytes(-2, 0x0000, 6, &[100])).unwrap(),
            "0.000001"
        );
        // 0.0001（正好落在 -1 组的边界上）
        assert_eq!(
            numeric_to_text(&numeric_bytes(-1, 0x0000, 4, &[1])).unwrap(),
            "0.0001"
        );
        // 特殊值
        assert_eq!(
            numeric_to_text(&numeric_bytes(0, 0xC000, 0, &[])).unwrap(),
            "NaN"
        );
        assert_eq!(
            numeric_to_text(&numeric_bytes(0, 0xD000, 0, &[])).unwrap(),
            "Infinity"
        );
        assert_eq!(
            numeric_to_text(&numeric_bytes(0, 0xF000, 0, &[])).unwrap(),
            "-Infinity"
        );
        // 头不完整 / 组越界 → 报错（不 panic、不瞎猜）
        assert!(numeric_to_text(&[0, 1, 0, 0]).is_err());
        assert!(numeric_to_text(&numeric_bytes(0, 0, 0, &[10_000])).is_err());
    }

    #[test]
    fn interval_decodes_its_three_fields() {
        let bytes = |micros: i64, days: i32, months: i32| -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(&micros.to_be_bytes());
            out.extend_from_slice(&days.to_be_bytes());
            out.extend_from_slice(&months.to_be_bytes());
            out
        };
        // 1 day 02:03:04
        assert_eq!(
            interval_to_text(&bytes(
                2 * 3600 * 1_000_000 + 3 * 60 * 1_000_000 + 4 * 1_000_000,
                1,
                0
            ))
            .unwrap(),
            "1 day 02:03:04"
        );
        // 1 mon 2 days（没有时间部分）
        assert_eq!(interval_to_text(&bytes(0, 2, 1)).unwrap(), "1 mon 2 days");
        // 1 year 3 mons → 15 个月
        assert_eq!(interval_to_text(&bytes(0, 0, 15)).unwrap(), "1 year 3 mons");
        // 负的时间部分（-1 秒）
        assert_eq!(
            interval_to_text(&bytes(-1_000_000, 0, 0)).unwrap(),
            "-00:00:01"
        );
        // 小数秒：1.5 秒
        assert_eq!(
            interval_to_text(&bytes(1_500_000, 0, 0)).unwrap(),
            "00:00:01.5"
        );
        // 零区间
        assert_eq!(interval_to_text(&bytes(0, 0, 0)).unwrap(), "00:00:00");
        // 超过 24 小时的部分按小时打（PG 不把它归一成天）
        assert_eq!(
            interval_to_text(&bytes(25 * 3600 * 1_000_000, 0, 0)).unwrap(),
            "25:00:00"
        );
        assert!(interval_to_text(&[0; 8]).is_err());
    }

    #[test]
    fn interval_parts_and_array_literal_are_shared() {
        // sqlx 侧（PgInterval）与 wire 侧共用同一份格式化
        assert_eq!(
            interval_parts_to_text(1, 2, 7_380_000_000),
            "1 mon 2 days 02:03:00"
        );
        assert_eq!(interval_parts_to_text(0, 0, 0), "00:00:00");

        assert_eq!(array_literal(["1".to_string(), "2".to_string()]), "{1,2}");
        // 含逗号的文本元素要加引号（不然分不回来）
        assert_eq!(
            array_literal(["a,b".to_string(), "c".to_string()]),
            "{\"a,b\",c}"
        );
        // 空串按 PG 的规矩也要引号
        assert_eq!(array_literal([String::new()]), "{\"\"}");
    }

    #[test]
    fn inet_decodes_ipv4_and_ipv6() {
        // 192.168.3.138/32 → 只打地址（netmask 满位且不是 cidr）
        let mut v4 = vec![2, 32, 0, 4];
        v4.extend_from_slice(&[192, 168, 3, 138]);
        assert_eq!(inet_to_text(&v4).unwrap(), "192.168.3.138");

        // 192.168.3.0/24 → 带网段
        let mut v4_24 = vec![2, 24, 0, 4];
        v4_24.extend_from_slice(&[192, 168, 3, 0]);
        assert_eq!(inet_to_text(&v4_24).unwrap(), "192.168.3.0/24");

        // cidr 即便满位也带网段
        let mut v4_cidr = vec![2, 32, 1, 4];
        v4_cidr.extend_from_slice(&[10, 0, 0, 1]);
        assert_eq!(inet_to_text(&v4_cidr).unwrap(), "10.0.0.1/32");

        // IPv6 回环
        let mut v6 = vec![3, 128, 0, 16];
        v6.extend_from_slice(&Ipv6Addr::LOCALHOST.octets());
        assert_eq!(inet_to_text(&v6).unwrap(), "::1");

        // 长度与字节数不符 → 报错
        assert!(inet_to_text(&[2, 32, 0, 4, 1, 2]).is_err());
        // 未知地址族 → 报错
        assert!(inet_to_text(&[9, 32, 0, 4, 1, 2, 3, 4]).is_err());
    }

    #[test]
    fn point_decodes_two_doubles() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&1.5f64.to_be_bytes());
        bytes.extend_from_slice(&(-2.25f64).to_be_bytes());
        assert_eq!(point_to_text(&bytes).unwrap(), "(1.5,-2.25)");

        let mut ints = Vec::new();
        ints.extend_from_slice(&1.0f64.to_be_bytes());
        ints.extend_from_slice(&2.0f64.to_be_bytes());
        assert_eq!(point_to_text(&ints).unwrap(), "(1,2)");

        assert!(point_to_text(&[0; 8]).is_err());
    }

    /// `TIMETZ`：微秒 + 时区秒（西为正）。
    #[test]
    fn timetz_decodes_time_and_offset() {
        let mut bytes = Vec::new();
        // 12:34:56.123456 东八区
        bytes.extend_from_slice(&((12 * 3600 + 34 * 60 + 56) as i64 * 1_000_000 + 123_456).to_be_bytes());
        bytes.extend_from_slice(&(-28_800i32).to_be_bytes());
        assert_eq!(timetz_to_text(&bytes).unwrap(), "12:34:56.123456+08");

        // 无小数秒 + 西五区
        let mut plain = Vec::new();
        plain.extend_from_slice(&((9 * 3600 + 5 * 60) as i64 * 1_000_000).to_be_bytes());
        plain.extend_from_slice(&(18_000i32).to_be_bytes());
        assert_eq!(timetz_to_text(&plain).unwrap(), "09:05:00-05");

        // 半小时时区（印度 +05:30）与带秒的历史时区
        let mut half = Vec::new();
        half.extend_from_slice(&0i64.to_be_bytes());
        half.extend_from_slice(&(-19_800i32).to_be_bytes());
        assert_eq!(timetz_to_text(&half).unwrap(), "00:00:00+05:30");

        let mut odd = Vec::new();
        odd.extend_from_slice(&0i64.to_be_bytes());
        odd.extend_from_slice(&(-(3600 + 5 * 60 + 30) as i32).to_be_bytes());
        assert_eq!(timetz_to_text(&odd).unwrap(), "00:00:00+01:05:30");

        assert!(timetz_to_text(&[0; 8]).is_err());
    }

    /// `MONEY`：int64 百分数 → 两位小数。
    #[test]
    fn money_decodes_cents() {
        assert_eq!(money_to_text(&1234i64.to_be_bytes()).unwrap(), "12.34");
        assert_eq!(money_to_text(&(-1234i64).to_be_bytes()).unwrap(), "-12.34");
        assert_eq!(money_to_text(&5i64.to_be_bytes()).unwrap(), "0.05");
        assert!(money_to_text(&[0; 4]).is_err());
    }

    /// `BIT` / `VARBIT`：位数 + MSB 优先的位数据。
    #[test]
    fn bit_decodes_bit_string() {
        // 4 位 1010 → 0b1010_0000
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&4i32.to_be_bytes());
        bytes.push(0b1010_0000);
        assert_eq!(bit_to_text(&bytes).unwrap(), "1010");

        // 9 位跨字节：1 11111111
        let mut nine = Vec::new();
        nine.extend_from_slice(&9i32.to_be_bytes());
        nine.push(0b1111_1111);
        nine.push(0b1000_0000);
        assert_eq!(bit_to_text(&nine).unwrap(), "111111111");

        // 0 位是合法的空串（PG 允许 bit(0)）
        let mut empty = Vec::new();
        empty.extend_from_slice(&0i32.to_be_bytes());
        assert_eq!(bit_to_text(&empty).unwrap(), "");

        // 位数据不足 → 报错
        let mut short = Vec::new();
        short.extend_from_slice(&9i32.to_be_bytes());
        short.push(0xff);
        assert!(bit_to_text(&short).is_err());
    }
}
