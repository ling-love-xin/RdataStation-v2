//! 迁移目录是 `include_dir!` 编译期嵌入的：不声明依赖，新增一个 `.sql` 文件不会
//! 触发本 crate 重编，迁移就会静默不生效（表现为“表里没这列”这类运行期报错）。
//! 这里把整个 `migrations/` 目录声明为构建输入，任何增删改都会重新嵌入。

fn main() {
    println!("cargo:rerun-if-changed=migrations");
}