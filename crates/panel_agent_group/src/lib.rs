//! Cute 的「工作群」协作契约：角色（persona）、座位 `(agent, role)`、群、任务板。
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
//! - **主键是 uuid，文件名固定**（`roles.json` / `groups.json` / …）。绝不做
//!   「名字 → 文件名」映射：`sanitize("a b") == sanitize("a_b")` 会让两个群共用一个档，
//!   删后重建同名就继承别人的全部聊天历史——这是拿事故换来的。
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
pub mod error;
pub mod groups_file;
pub mod persona;
pub mod roles_file;
pub mod storage;
pub mod tasks_file;

// OMJF-00000 改判 A：`Seat` / `SeatBoard` / `SeatId` 随死层一并从契约与导出中移除
// （座位语义由左栏 roster_order.json / roster_pins.json 单点承载，见 contract.rs 说明）。
pub use contract::{
    AgentId, Group, GroupId, GroupMember, Membership, NewRole, Role, RoleColor, RoleId, Task,
    TaskBoard, TaskId, TaskStatus,
};
pub use error::{ContractError, StorageError};
pub use storage::{ArchiveRoot, Load, Store};
