// 责任: 钉住运行期模式与预设的单向对应、稳定键往返与形态归属。

use rds_editor_model::spec::Shape;
use rds_editor_model::spec::mode::Mode;
use rds_editor_model::spec::preset::{self, ALL as ALL_PRESETS};

#[test]
fn every_mode_round_trips_through_its_key() {
    for mode in Mode::ALL {
        assert_eq!(
            Mode::of_key(mode.key()),
            Some(mode),
            "键 {} 应能反查回自己",
            mode.key()
        );
    }
    assert_eq!(
        Mode::of_key("notebook"),
        None,
        "认不出的键不得兜底成某个模式"
    );
    assert_eq!(Mode::of_key(""), None);
}

#[test]
fn selection_order_is_general_sql_analysis() {
    assert_eq!(Mode::ALL, [Mode::General, Mode::Sql, Mode::Analysis]);
    assert_eq!(Mode::Analysis.key(), "analysis");
    assert_eq!(Mode::Sql.key(), "sql");
    assert_eq!(
        Mode::General.key(),
        "text",
        "通用沿用历史键 text，改名会让老会话读不回来"
    );
}

#[test]
fn only_analysis_asks_for_cells() {
    assert_eq!(Mode::Analysis.shape(), Shape::Cells);
    assert_eq!(Mode::Sql.shape(), Shape::Single);
    assert_eq!(Mode::General.shape(), Shape::Single);
}

#[test]
fn presets_map_to_modes_one_way_and_labels_agree() {
    let expected = [
        (preset::GENERAL, Mode::General),
        (preset::SQL, Mode::Sql),
        (preset::ANALYSIS, Mode::Analysis),
    ];
    for (preset, mode) in expected {
        assert_eq!(
            preset.mode(),
            mode,
            "预设 {} 应映射到 {}",
            preset.key,
            mode.key()
        );
        assert_eq!(
            preset.label,
            mode.label(),
            "预设与模式的展示名必须是同一个字面串"
        );
        assert_eq!(preset.key, mode.key(), "键必须同值（排障与持久化对齐）");
        assert_eq!(preset.shape(), mode.shape(), "预设的形态必须与模式一致");
    }
}

#[test]
fn all_presets_cover_all_modes() {
    let modes: Vec<Mode> = ALL_PRESETS.iter().map(|preset| preset.mode()).collect();
    let mut sorted = modes.clone();
    sorted.sort();
    assert_eq!(sorted, Mode::ALL.to_vec(), "三份预设必须恰好覆盖三种模式");
}

/// `Mode::infer` 是"打开那一刻默认模式"的**唯一实现**（宿主与 UI 都调它）。
///
/// 判据只有两个输入：形态与语言。单元序列一律分析；单文档且语言是 sql 才是 SQL；
/// 其余（含 python / json / plain / auto）一律通用。
#[test]
fn infer_reads_only_shape_and_language() {
    use rds_editor_model::ids::LangId;
    use rds_editor_model::lang::registry::{AUTO, JSON, PLAIN, PYTHON, SQL};

    assert_eq!(
        Mode::infer(Shape::Cells, SQL),
        Mode::Analysis,
        "单元序列就是分析"
    );
    assert_eq!(
        Mode::infer(Shape::Cells, PLAIN),
        Mode::Analysis,
        "形态压过语言"
    );
    assert_eq!(
        Mode::infer(Shape::Single, SQL),
        Mode::Sql,
        "单文档 + sql = SQL 外壳"
    );
    for lang in [PLAIN, AUTO, PYTHON, JSON, LangId::new("unknown")] {
        assert_eq!(
            Mode::infer(Shape::Single, lang),
            Mode::General,
            "{} 不是 SQL 语言，单文档只能落通用",
            lang.as_str()
        );
    }
}
