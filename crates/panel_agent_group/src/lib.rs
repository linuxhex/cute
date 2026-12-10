//! Cute 的「工作群」协作契约：角色（persona 独立实体）、群（数据 + 工作目录）、
//! 群消息（一个群一条线程）、任务板。
//!
//! **契约层没有座位**：`Seat`/`SeatBoard`/`SEAT_LIMIT` 已于 2026-12-06 整段删除
//! （见 `contract.rs` 末尾的历史说明）。来源工程 `electron/ipc/contract.ts` 全文
//! grep `seat` 零命中——座位是渲染层 localStorage 偏好，不是实体。
//! 这里的「身份」只有两件事：角色（`RoleId` 独立主键，与 agent 无关，可被任意多
//! agent 与任意多个群复用）与群（`GroupId` + realpath 后的 `cwd` 定归属）。
//!
//! ## 这一代是扁平的，不是协调者的
//!
//! 本 crate 是**重写**，不是从历史恢复。三代口径必须先分清，读错代会把已否决的设计请回来：
//!
//! **第一代 · 协调者权威**（2026-11-02，`docs/adr/20261102-agent-group-collab-protocol.md`
//! 与 `docs/agent-team/roles/` 七张固定角色卡）：扩编权与派工权同属 coordinator、
//! `SPAWN/DESPAWN` 角色副本、`MAX_ROLE_REPLICAS=3`。
//! **已被推翻，只当历史，禁止当规格。**
//!
//! **第二代 · 扁平落地**（2026-11-08~13）：无协调者、无固定角色、成员全部用户自建
//! （`docs/agent_group_collaboration_design.md:93`：「选一个当协调者/默认接话人的 UI——
//! 那是把 pm 换个名字塞回来，违背扁平决定」）。这一代的代码在 `9be6cf455` 被整体删除。
//!
//! **第三代 · panel**（来源工程 `/Users/caomunian/Study/panel`）：群是数据不是进程；
//! `[[HANDOFF member=…]]` 定向接力、1 跳封顶。本 crate 的契约字段与上限取自这一代。
//!
//! ## 本 crate 的死规矩
//!
//! - **不建 Thread 实体**。panel 实测 `threadId == group.id`（`collab/store.ts:361`），
//!   一群一条共享上下文不需要第二个标识；建了就是自造第二份真相。
//!   落到代码上就是 [`contract::Group::thread_id`] 是**读出口而不是字段**
//!   （来源工程也不把它写进 md 载体：`groupFile.ts:99` 解析时 `threadId: id` 现算），
//!   而群消息一律按这个 id 寻址（[`messages_file`]）。
//! - **主键是 uuid，文件名固定**（`roles.json` / `groups.json` / …）。绝不做
//!   「名字 → 文件名」映射：`sanitize("a b") == sanitize("a_b")` 会让两个群共用一个档，
//!   删后重建同名就继承别人的全部聊天历史——这是拿事故换来的。
//!   群消息载体 [`messages_file`] 是本条的**严格执行者**（档名 = `thread_id`，无名字成分）；
//!   三个 `*_file.rs` 的 md 载体仍带 `<slug>--` 前缀（人读优先），其 id 段一律取全量主键的
//!   前 8 字——「谁是真相」的收口（批次 D1）不在本轮，见交付报告。
//! - **派生字段必须有生产者**。不从 `blocked_by` 反推 `status`（历史教训：
//!   `group_status_from_tasks` 零生产者 → 恒显 Paused、单测全绿却恒错）。
//! - **坏档不许静默当不存在**：`Load::Corrupt` 会备份原档并拒绝覆盖写，
//!   必须显式 `resolve_quarantine()` 才恢复写权限。
//! - **落点不得在 agent 配置目录内**（`.claude` / `.qoder` / `.cwork`），由
//!   [`storage::ArchiveRoot::new`] 代码级拒绝。
//! - 角色**不带任何权限字段**：权限在会话 intent 层，别造「带权限档的角色」。
//! - `description` 给人看（列表/tooltip），`persona` 给模型看（注入正文）。混用会让
//!   选单变成读论文。
//!
//! 依赖纪律：只用 workspace 既有依赖，零新增第三方 crate。

pub mod contract;
pub mod dispatch;
pub mod error;
pub mod groups_file;
pub mod messages_file;
pub mod persona;
pub mod roles_file;
pub mod storage;
pub mod tasks_file;

// OMJF-00000 改判 A：`Seat` / `SeatBoard` / `SeatId` 随死层一并从契约与导出中移除
// （「把角色摆到哪儿」是左栏 roster_order.json / roster_pins.json 的偏好，见 contract.rs 说明）。
pub use contract::{
    AgentId, Group, GroupId, GroupMatch, GroupMember, GroupMessage, Membership, MessageId, NewRole,
    Role, RoleColor, RoleId, Task, TaskBoard, TaskId, TaskStatus, canonical_cwd,
    color_for_identity, group_for, identity_key,
};
pub use error::{ContractError, StorageError};
pub use storage::{ArchiveRoot, Load, Store};
