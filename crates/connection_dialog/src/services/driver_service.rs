use engine::persistence::driver_store::{DataSourceType, Driver};
use engine::persistence::global_db::GlobalDatabaseManager;
use shared::error::CoreError;

/// 驱动管理服务：驱动目录读取（类型清单 / 驱动清单）。
///
/// 收尾（2026-12-08）：早期版本另有 `check_driver_for_project` / `list_driver_files` /
/// `install_driver` 与 `DriverAvailability` 枚举，全仓已无任何调用方（全量 grep 仅命中定义处），
/// 且 `install_driver` 只是一句"后续版本开放"的占位错误——留着等于给后来的人一个假接口。
/// 驱动安装的真实入口是「插件管理」页（`show_plugin_manager`），不从这里走。
pub struct DriverService {
    global_db: &'static GlobalDatabaseManager,
}

impl DriverService {
    /// 创建驱动服务实例
    pub fn new(global_db: &'static GlobalDatabaseManager) -> Self {
        Self { global_db }
    }

    /// 获取所有可用驱动的定义列表
    pub async fn get_available_drivers(&self) -> Result<Vec<Driver>, CoreError> {
        self.global_db.get_all_drivers().await
    }

    /// 获取数据源类型目录
    pub async fn get_data_source_types(&self) -> Result<Vec<DataSourceType>, CoreError> {
        self.global_db.list_data_source_types().await
    }
}
