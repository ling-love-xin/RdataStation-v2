-- 043: 清掉 031 把草稿出处抄进 `origin_*` 的那批行。
--
-- 背景：031 曾把 `promoted_from LIKE 'scratchpad/%'` 的行回填成
-- `origin_kind='scratchpad'` + `origin_ref={"rel":...}`。但出处模型只认
-- `project` / `global` 两档（`analytics_resource/src/model/origin.rs::describe`），
-- 草稿这一跳的权威列是 `promoted_from`，那批 `origin_ref` **没有任何读者**。
-- 031 已改成不再回填（新库不会产生），这里负责把老库已经写进去的擦掉，
-- 否则同一状态两处记录、且其中一处是指向不存在枚举值的死数据。
--
-- 只动 `origin_kind='scratchpad'`（枚举里不存在的档位），`promoted_from` 一律保留。

UPDATE analytics_resources
SET origin_kind = NULL,
    origin_ref = NULL
WHERE origin_kind = 'scratchpad';