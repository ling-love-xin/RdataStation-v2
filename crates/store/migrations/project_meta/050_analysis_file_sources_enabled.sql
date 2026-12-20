-- 050：文件层补「停用位」
--
-- 口径见 docs/architecture/layout/add-source-registry.md §2.4：
-- 文件源与源层登记共用一套"停用不删行"的语义——停用只影响启动重放，
-- 不删登记、不删已产出的对象。默认 1（老行全部保持"启用"）。
--
-- 旧库回落：`analysis_file_sources::ensure_tables` 里按 PRAGMA 补同一列，
-- 迁移没跑也能读写（与 045 / 046 的做法一致）。

ALTER TABLE analysis_file_sources
    ADD COLUMN enabled INTEGER NOT NULL DEFAULT 1;
