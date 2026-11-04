-- 会话恢复与历史清理的热点查询原本都是全表扫描（EXPLAIN QUERY PLAN 结果为 SCAN）。
-- blocks 随使用时长持续增长，是三者中唯一会长期膨胀的表，按 pane 读取/清理历史时尤其明显。
CREATE INDEX IF NOT EXISTS idx_blocks_pane_leaf_uuid ON blocks (pane_leaf_uuid);

-- 恢复会话时按 window 取 tabs、按 tab 取 pane_nodes，此前无索引。
CREATE INDEX IF NOT EXISTS idx_tabs_window_id ON tabs (window_id);
CREATE INDEX IF NOT EXISTS idx_pane_nodes_tab_id ON pane_nodes (tab_id);
