// 责任: 启动装配 `editor_install::install` 的集成断言——插座被插上、空工作台也能装、重复装配如实拒绝。
//
// 为什么单独一套：`install` 用进程级常量保存执行通道（`Spawner` 的 runtime 必须活到进程结束），
// 因此一份进程只能成功装配一次；与 `editor_ports` 那套（多个用例随意构造）分开跑，避免互相抢常量。

use workbench::panels::Shared;

#[test]
fn install_plugs_the_gateway_into_the_socket_and_refuses_a_second_time() {
    // 空工作台：没有连接、没有项目——端口实现本身不依赖数据，装配必须照样成立
    let shared = Shared::new();
    assert!(shared.editor_gateway().is_none(), "装之前插座必须是空的");

    rds_app::editor_install::install(&shared, rds_app::editor_ports::SCRIPT_TIMEOUT_MS)
        .expect("空工作台也要能装");
    let gateway = shared.editor_gateway().expect("装完插座必须有实现");
    // 新装的工作台没有文档：tab 条应为空，而不是塞一份假文档
    assert!(gateway.documents().is_empty());
    assert!(gateway.active().is_none());

    // 第二次装配：执行通道的 runtime 只允许一份，这里必须如实报错而不是悄悄再开一条
    let second =
        rds_app::editor_install::install(&shared, rds_app::editor_ports::SCRIPT_TIMEOUT_MS);
    assert_eq!(
        second.expect_err("第二次装配要失败"),
        "执行通道已经装过一份，不能重复装配"
    );
}
