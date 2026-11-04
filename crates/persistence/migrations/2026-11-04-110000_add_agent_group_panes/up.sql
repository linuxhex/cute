-- 群聊 pane 此前只存了 pane kind，群身份（群名）完全没有落盘：
-- 恢复时一律用 "Group #<pane_node_id>" 占位，导致所有群恢复成同一个名字、
-- 共用同一份存档文件（同名群互相覆盖），重启后成员和消息看似"凭空消失"。
CREATE TABLE IF NOT EXISTS agent_group_panes (
    id INTEGER PRIMARY KEY,
    group_name TEXT NOT NULL
);
