//! 契约层：角色 / 座位 / 群 / 任务的数据形状与不变量。
//!
//! 这里是**唯一的字面量来源**：上限、色板名单、身份键格式都只在本模块声明一次，
//! 上层（页签、岛、侧栏、右栏）与落盘层都从这里取，两侧各写一份必然漂移
//! （panel 侧把「别在两侧各写一份字面量」写进了门禁，本仓同理）。
//!
//! 长度一律按 **char（Unicode 标量）** 计，不按 UTF-16 code unit、也不按字节：
//! 这是对来源工程的一处有意偏离——它用 JS `string.length`（UTF-16），中文恰好够用、
//! emoji 会占两位。Rust 按 char 计更贴近「人能看到的字数」，代价是与来源工程的
//! 边界值不完全等价，所以边界一律以本模块常量为准，不在别处复制数字。

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::ContractError;

// ---------------------------------------------------------------------------
// 上限：契约的一部分，改动等于改线协议
// ---------------------------------------------------------------------------

/// 角色名上限（来源：panel `contract.ts:751`）。
pub const ROLE_NAME_MAX: usize = 80;
/// 一句话描述上限——给人看，不是给模型看（`contract.ts:757`）。
pub const ROLE_DESCRIPTION_MAX: usize = 200;
/// 人设正文上限——开会话时注入给模型的那一段（`contract.ts:760`）。
pub const ROLE_PERSONA_MAX: usize = 8_000;
/// 群名上限（`contract.ts:707`）。
pub const GROUP_NAME_MAX: usize = 120;
/// 群工作目录字符串上限。
pub const GROUP_CWD_MAX: usize = 1_024;
/// 角色绑定的模型名上限。
pub const MODEL_NAME_MAX: usize = 120;
/// 群成员上限（`collab/store.ts:33`：成员宜少，人多排队久）。
pub const MEMBER_LIMIT: usize = 10;
/// 座位上限（`UiStore.tsx:151-172`）。
pub const SEAT_LIMIT: usize = 12;
/// 座位 id 上限（身份键 + 实例后缀）。
pub const SEAT_ID_MAX: usize = 128;
/// 任务标题上限。
pub const TASK_TITLE_MAX: usize = 200;
/// 任务详情上限。
pub const TASK_DETAIL_MAX: usize = 8_000;
/// 自定义头像的字节上限：128px 方图 PNG 留足余量（约 256 KiB）。
pub const AVATAR_MAX_BYTES: usize = 256 * 1024;
/// 名称/正文里允许的 id 最大长度（uuid 本身 32，给未来命名 id 留余量）。
pub const ID_MAX: usize = 128;

// ---------------------------------------------------------------------------
// 色板：名单与顺序都是契约
// ---------------------------------------------------------------------------

/// 角色色。**变体顺序与 [`ROLE_COLORS`] 一致**，落色哈希按下标取模，
/// 顺序一旦变动，同一身份就会换一张脸——所以两者必须一起改。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoleColor {
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Pink,
    Cyan,
}

/// 八色名单（与来源工程 `ROLE_COLORS` 同一顺序）。
pub const ROLE_COLORS: [RoleColor; 8] = [
    RoleColor::Red,
    RoleColor::Orange,
    RoleColor::Yellow,
    RoleColor::Green,
    RoleColor::Blue,
    RoleColor::Purple,
    RoleColor::Pink,
    RoleColor::Cyan,
];

impl RoleColor {
    /// 在名单里的下标。
    pub fn index(self) -> usize {
        ROLE_COLORS
            .iter()
            .position(|c| *c == self)
            .unwrap_or_default()
    }

    /// 下标落色；越界回落到名单首项，不 panic。
    pub fn from_index(value: usize) -> Self {
        ROLE_COLORS[value % ROLE_COLORS.len()]
    }
}

/// FNV-1a 稳定散列。**不用随机数、不用列表下标**：同一身份任何时候都落同一色，
/// 重启后也不能变（来源工程 `agentAvatar.ts:35-45` 同规则）。
pub fn fnv1a(value: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// 身份键：`(agent, role)`——同一个 agent 坐不同角色就是不同的「谁」，该换一张脸。
/// 页签、岛、头像、座位去重都必须用这一个函数算，不许各自拼。
pub fn identity_key(agent_id: &str, role_id: Option<&str>) -> String {
    format!("{agent_id}::{}", role_id.unwrap_or_default())
}

/// 按身份稳定落色。座位降级成裸座（role 为 None）时身份键变化，色随之变化，
/// 这是预期语义：那已经不是刚才那个「谁」了。
pub fn color_for_identity(agent_id: &str, role_id: Option<&str>) -> RoleColor {
    RoleColor::from_index(fnv1a(&identity_key(agent_id, role_id)) as usize)
}

// ---------------------------------------------------------------------------
// id
// ---------------------------------------------------------------------------

/// 字符串 id 的模板：uuid v4 生成，反序列化走校验，**落盘后永不改**。
macro_rules! string_id {
    ($name:ident, $field:literal) => {
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(into = "String", try_from = "String")]
        pub struct $name(String);

        impl $name {
            /// 生成新 id。
            pub fn generate() -> Self {
                Self(uuid::Uuid::new_v4().simple().to_string())
            }

            /// 由调用方拼好的键构造（座位那种「身份键#实例后缀」走这里），同样过校验。
            pub fn build(value: impl Into<String>) -> Result<Self, ContractError> {
                Self::try_from(value.into())
            }

            /// 借用形态。
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> String {
                value.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = ContractError;

            /// 读档时同样经过这里：**非法 id 会让整份存档判为坏档**，
            /// 而不是静默变成一个空身份（坏档被当不存在是本仓换来过事故的红线）。
            fn try_from(value: String) -> Result<Self, Self::Error> {
                let len = value.chars().count();
                if value.trim().is_empty() {
                    return Err(ContractError::BadId {
                        field: $field,
                        value: String::new(),
                    });
                }
                if len > ID_MAX {
                    return Err(ContractError::BadId {
                        field: $field,
                        value: format!("…({len} 字)"),
                    });
                }
                Ok(Self(value))
            }
        }
    };
}

string_id!(RoleId, "角色");
string_id!(GroupId, "群");
string_id!(TaskId, "任务");
string_id!(AgentId, "agent");
string_id!(SeatId, "座位");

// ---------------------------------------------------------------------------
// 时间与小工具
// ---------------------------------------------------------------------------

/// Unix 毫秒时间戳。存档里是可读数字，不是日期字符串。
pub fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

fn check_len(field: &'static str, value: &str, max: usize) -> Result<(), ContractError> {
    let len = value.chars().count();
    if value.trim().is_empty() {
        return Err(ContractError::Empty { field });
    }
    if len > max {
        return Err(ContractError::TooLong { field, len, max });
    }
    Ok(())
}

/// 头像 sidecar 文件名（**只在这里拼**）。头像是独立 PNG 文件 + 档内路径指针，
/// 不把 base64 塞进 JSON：档是明文，要塞进去就既膨胀又不可 diff（来源工程给
/// data URL 设 400_000 字符上限就是在还这笔债）。
pub fn avatar_filename(kind: &str, id: &str) -> String {
    format!("avatars/{kind}-{id}.png")
}

/// 校验头像字节：非空、是 PNG、不超上限。返回字节数供上层记账。
pub fn validate_avatar_bytes(bytes: &[u8]) -> Result<usize, ContractError> {
    if bytes.is_empty() {
        return Err(ContractError::BadAvatar {
            reason: "内容为空"
        });
    }
    if bytes.len() > AVATAR_MAX_BYTES {
        return Err(ContractError::BadAvatar {
            reason: "超过 128px 方图 PNG 的体积上限",
        });
    }
    if bytes.len() < 8 || bytes[..8] != [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a] {
        return Err(ContractError::BadAvatar {
            reason: "不是 PNG 文件（头像必须是已解码后重新编码的 128px 方图 PNG）",
        });
    }
    Ok(bytes.len())
}

// ---------------------------------------------------------------------------
// 角色（persona 一等实体）
// ---------------------------------------------------------------------------

/// 新建角色的入参。
#[derive(Clone, Debug)]
pub struct NewRole {
    pub name: String,
    pub description: String,
    pub persona: String,
    /// `None` = 跟随会话默认模型。
    pub model: Option<String>,
    pub color: RoleColor,
    /// 已校验过的 sidecar 路径指针；`None` = 回落品牌 logo + 身份色。
    pub avatar: Option<String>,
    /// 只说明来源，**不代表只读**：内置角色同样可改可删，删了也不会被重新种回来。
    pub builtin: bool,
}

/// 角色。**没有权限字段**——权限在会话 intent 层，带权限档的角色是错误模型。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Role {
    pub id: RoleId,
    pub name: String,
    /// 给人看的一句话（列表/选单/tooltip）。
    pub description: String,
    /// 给模型看的正文（开会话时注入）。
    pub persona: String,
    pub model: Option<String>,
    pub color: RoleColor,
    pub avatar: Option<String>,
    pub builtin: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Role {
    /// 构造并逐字段校验；任一项不过就返回可展示的中文原因。
    pub fn create(input: NewRole) -> Result<Self, ContractError> {
        check_len("角色名", &input.name, ROLE_NAME_MAX)?;
        check_len("角色描述", &input.description, ROLE_DESCRIPTION_MAX)?;
        check_len("角色人设", &input.persona, ROLE_PERSONA_MAX)?;
        if let Some(model) = input.model.as_deref() {
            check_len("模型名", model, MODEL_NAME_MAX)?;
        }
        let at = now_millis();
        Ok(Self {
            id: RoleId::generate(),
            name: input.name,
            description: input.description,
            persona: input.persona,
            model: input.model,
            color: input.color,
            avatar: input.avatar,
            builtin: input.builtin,
            created_at: at,
            updated_at: at,
        })
    }

    /// patch 语义：只改传入的字段，**id 永不换**（座位与会话按 id 指向它）。
    pub fn rename(&mut self, name: &str) -> Result<(), ContractError> {
        check_len("角色名", name, ROLE_NAME_MAX)?;
        self.name = name.to_owned();
        self.updated_at = now_millis();
        Ok(())
    }

    /// 换人设正文。改完只影响之后开的会话，进行中那条不变（这条要在 UI 上说明，
    /// 否则用户会以为改完当前对话就换人了）。
    pub fn set_persona(&mut self, persona: &str) -> Result<(), ContractError> {
        check_len("角色人设", persona, ROLE_PERSONA_MAX)?;
        self.persona = persona.to_owned();
        self.updated_at = now_millis();
        Ok(())
    }

    /// 换头像指针（`None` = 回落品牌 logo + 身份色）。
    pub fn set_avatar(&mut self, avatar: Option<String>) {
        self.avatar = avatar;
        self.updated_at = now_millis();
    }

    /// 换身份色。**身份色给 logo，不随会话状态染色**（已拍板的视觉纪律）。
    pub fn set_color(&mut self, color: RoleColor) {
        self.color = color;
        self.updated_at = now_millis();
    }
}

// ---------------------------------------------------------------------------
// 群（数据，不是进程）
// ---------------------------------------------------------------------------

/// 群成员：存 `agent_id`，不存名字快照——否则删掉 agent 后留下「幽灵成员」，
/// 仍能 @ 出来起 CLI，UI 里又再也删不掉（来源工程 B1 同一结论）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupMember {
    pub agent_id: AgentId,
    pub added_at: i64,
}

/// 工作群。**没有 threadId 字段**：一群一条共享上下文由 `id` 承担，
/// 再挂一个等于自造第二份真相。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub id: GroupId,
    /// 展示名。**主键 `id` 永不随改名变化**，改名只动这里。
    pub display_name: String,
    /// 群的归属判据：realpath 后的工作目录（只在模型层判定，界面传来的 groupId 不算）。
    pub cwd: String,
    pub members: Vec<GroupMember>,
    pub avatar: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// 加成员的结果——区分「真加上了」和「本来就在」，不许静默吞。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Membership {
    Added,
    Already,
}

impl Group {
    pub fn new(name: &str, cwd: &str) -> Result<Self, ContractError> {
        check_len("群名", name, GROUP_NAME_MAX)?;
        check_len("群目录", cwd, GROUP_CWD_MAX)?;
        let at = now_millis();
        Ok(Self {
            id: GroupId::generate(),
            display_name: name.to_owned(),
            cwd: cwd.to_owned(),
            members: Vec::new(),
            avatar: None,
            created_at: at,
            updated_at: at,
        })
    }

    pub fn rename(&mut self, name: &str) -> Result<(), ContractError> {
        check_len("群名", name, GROUP_NAME_MAX)?;
        self.display_name = name.to_owned();
        self.updated_at = now_millis();
        Ok(())
    }

    /// 加成员；重复加返回 [`Membership::Already`] 且**不新增**（两个成员不能是同一身份）。
    pub fn add_member(&mut self, agent_id: AgentId) -> Result<Membership, ContractError> {
        if self.members.iter().any(|m| m.agent_id == agent_id) {
            return Ok(Membership::Already);
        }
        if self.members.len() >= MEMBER_LIMIT {
            return Err(ContractError::MembersFull { max: MEMBER_LIMIT });
        }
        self.members.push(GroupMember {
            agent_id,
            added_at: now_millis(),
        });
        self.updated_at = now_millis();
        Ok(Membership::Added)
    }

    /// 移成员；不在群里就明确报错，不假装成功。
    pub fn remove_member(&mut self, agent_id: &AgentId) -> Result<(), ContractError> {
        let before = self.members.len();
        self.members.retain(|m| &m.agent_id != agent_id);
        if self.members.len() == before {
            return Err(ContractError::NotMember);
        }
        self.updated_at = now_millis();
        Ok(())
    }

    pub fn has_member(&self, agent_id: &AgentId) -> bool {
        self.members.iter().any(|m| &m.agent_id == agent_id)
    }

    /// 除 `keep` 外的其他成员——路由（@ 定向 / 兜底选谁）用它，不许各处自己筛。
    pub fn other_members(&self, keep: &AgentId) -> Vec<&AgentId> {
        self.members
            .iter()
            .filter(|m| &m.agent_id != keep)
            .map(|m| &m.agent_id)
            .collect()
    }
}

// ---------------------------------------------------------------------------
// 座位 (agent, role)
// ---------------------------------------------------------------------------

/// 座位：`(agent_id, role_id)` 二元组的一次占用。
///
/// id 自带实例后缀，所以**删掉角色只会让座位降级为裸座，不会把整排座位弄丢**；
/// 反过来角色重建也不会误认领旧座位。去重键是 [`identity_key`]，不是 agent_id：
/// 同一个 qoder 可以同时坐「代码审查」和「文档撰写」两把椅子。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seat {
    pub id: SeatId,
    pub agent_id: AgentId,
    pub role_id: Option<RoleId>,
    /// 用户给座位起的标签；`None` = 显示角色名（角色也没有就显示 agent 名）。
    pub label: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Seat {
    /// 开一把椅子：id = 身份键 + 实例后缀，此后换角色也不变。
    pub fn new(agent_id: AgentId, role_id: Option<RoleId>) -> Result<Self, ContractError> {
        let key = identity_key(agent_id.as_str(), role_id.as_ref().map(RoleId::as_str));
        let suffix: String = uuid::Uuid::new_v4()
            .simple()
            .to_string()
            .chars()
            .take(6)
            .collect();
        let id = SeatId::build(format!("{key}#{suffix}"))?;
        let at = now_millis();
        Ok(Self {
            id,
            agent_id,
            role_id,
            label: None,
            created_at: at,
            updated_at: at,
        })
    }

    /// 去重键（同一 (agent, role) 的座位互相识别用这个）。
    pub fn key(&self) -> String {
        identity_key(
            self.agent_id.as_str(),
            self.role_id.as_ref().map(RoleId::as_str),
        )
    }

    /// 换角色或降级为裸座；**座位 id 不变**，所以钉位顺序不会被打乱。
    pub fn set_role(&mut self, role_id: Option<RoleId>) {
        self.role_id = role_id;
        self.updated_at = now_millis();
    }

    pub fn set_label(&mut self, label: Option<String>) -> Result<(), ContractError> {
        if let Some(label) = label.as_deref() {
            check_len("座位标签", label, ROLE_NAME_MAX)?;
        }
        self.label = label;
        self.updated_at = now_millis();
        Ok(())
    }
}

/// 座位名单：负责上限与去重（上限 12）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatBoard {
    pub seats: Vec<Seat>,
}

impl SeatBoard {
    /// 加座位；同身份键已存在就返回 [`Membership::Already`]，不重复占位。
    pub fn add(
        &mut self,
        agent_id: AgentId,
        role_id: Option<RoleId>,
    ) -> Result<Membership, ContractError> {
        let candidate = Seat::new(agent_id, role_id)?;
        if self.seats.iter().any(|s| s.key() == candidate.key()) {
            return Ok(Membership::Already);
        }
        if self.seats.len() >= SEAT_LIMIT {
            return Err(ContractError::SeatsFull { max: SEAT_LIMIT });
        }
        self.seats.push(candidate);
        Ok(Membership::Added)
    }

    pub fn remove(&mut self, seat_id: &SeatId) -> bool {
        let before = self.seats.len();
        self.seats.retain(|s| &s.id != seat_id);
        self.seats.len() != before
    }

    pub fn find(&self, seat_id: &SeatId) -> Option<&Seat> {
        self.seats.iter().find(|s| &s.id == seat_id)
    }

    pub fn find_mut(&mut self, seat_id: &SeatId) -> Option<&mut Seat> {
        self.seats.iter_mut().find(|s| &s.id == seat_id)
    }

    /// 角色被删后调用：把指向它的座位降级为裸座，**不删座位本身**。
    pub fn demote_seats_of_role(&mut self, role_id: &RoleId) -> usize {
        let mut touched = 0;
        for seat in &mut self.seats {
            if seat.role_id.as_ref() == Some(role_id) {
                seat.set_role(None);
                touched += 1;
            }
        }
        touched
    }
}

// ---------------------------------------------------------------------------
// 任务板
// ---------------------------------------------------------------------------

/// 任务状态。**只有生产者显式写入才变**——不从依赖边反推（历史教训：
/// `group_status_from_tasks` 零生产者，恒显 Paused，单测全绿却恒错）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Pending,
    InProgress,
    Completed,
    Blocked,
}

/// 任务：归属可为空（空 = 不属于任何群的全局待办）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: TaskId,
    pub group_id: Option<GroupId>,
    pub title: String,
    pub detail: String,
    /// 派给哪个 agent；`None` = 还没派。
    pub assignee: Option<AgentId>,
    pub status: TaskStatus,
    /// 被哪些任务挡住（与 [`Task::blocks`] 是同一双向边的两面）。
    pub blocked_by: Vec<TaskId>,
    pub blocks: Vec<TaskId>,
    /// 绑定到哪个会话；只在会话真的起来之后绑，否则右栏会出现点不开的关联。
    pub session_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Task {
    pub fn new(
        title: &str,
        detail: &str,
        group_id: Option<GroupId>,
    ) -> Result<Self, ContractError> {
        check_len("任务标题", title, TASK_TITLE_MAX)?;
        if detail.chars().count() > TASK_DETAIL_MAX {
            return Err(ContractError::TooLong {
                field: "任务详情",
                len: detail.chars().count(),
                max: TASK_DETAIL_MAX,
            });
        }
        let at = now_millis();
        Ok(Self {
            id: TaskId::generate(),
            group_id,
            title: title.to_owned(),
            detail: detail.to_owned(),
            assignee: None,
            status: TaskStatus::Pending,
            blocked_by: Vec::new(),
            blocks: Vec::new(),
            session_id: None,
            created_at: at,
            updated_at: at,
        })
    }

    pub fn set_status(&mut self, status: TaskStatus) {
        if self.status != status {
            self.status = status;
            self.updated_at = now_millis();
        }
    }
}

/// 任务集合。**依赖操作一律走这里**，因为它同时改两条任务，
/// 调用方手工增量替换必漏另一条（已实测过的坑）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskBoard {
    pub tasks: BTreeMap<TaskId, Task>,
}

impl TaskBoard {
    pub fn insert(&mut self, task: Task) {
        self.tasks.insert(task.id.clone(), task);
    }

    pub fn get(&self, id: &TaskId) -> Option<&Task> {
        self.tasks.get(id)
    }

    /// 删任务，并把它在别人身上的依赖边一起清掉（不留悬空引用）。
    pub fn remove(&mut self, id: &TaskId) -> Option<Task> {
        let removed = self.tasks.remove(id);
        if removed.is_some() {
            for task in &mut self.tasks.values_mut() {
                task.blocked_by.retain(|b| b != id);
                task.blocks.retain(|b| b != id);
            }
        }
        removed
    }

    /// 加一条依赖：`task` 被 `blocker` 挡住。双向边同时写，幂等。
    pub fn add_dependency(&mut self, task: &TaskId, blocker: &TaskId) -> Result<(), ContractError> {
        if task == blocker {
            return Err(ContractError::SelfDependency);
        }
        if !self.tasks.contains_key(task) {
            return Err(ContractError::UnknownTask {
                id: task.to_string(),
            });
        }
        if !self.tasks.contains_key(blocker) {
            return Err(ContractError::UnknownTask {
                id: blocker.to_string(),
            });
        }
        let blocker_id = blocker.clone();
        let task_id = task.clone();
        if let Some(current) = self.tasks.get_mut(&task_id)
            && !current.blocked_by.contains(&blocker_id)
        {
            current.blocked_by.push(blocker_id.clone());
            current.updated_at = now_millis();
        }
        if let Some(current) = self.tasks.get_mut(&blocker_id)
            && !current.blocks.contains(&task_id)
        {
            current.blocks.push(task_id);
            current.updated_at = now_millis();
        }
        Ok(())
    }

    /// 删一条依赖，同样两面一起删。
    pub fn remove_dependency(&mut self, task: &TaskId, blocker: &TaskId) {
        if let Some(current) = self.tasks.get_mut(task) {
            current.blocked_by.retain(|b| b != blocker);
            current.updated_at = now_millis();
        }
        if let Some(current) = self.tasks.get_mut(blocker) {
            current.blocks.retain(|b| b != task);
            current.updated_at = now_millis();
        }
    }

    /// 还没做完的挡路者。只读展示用——它有真生产者（上面那两条边），
    /// 所以可以出现在 UI 上；`status` 不从这里推。
    pub fn open_blockers(&self, task: &TaskId) -> Vec<&TaskId> {
        self.tasks
            .get(task)
            .into_iter()
            .flat_map(|t| t.blocked_by.iter())
            .filter(|b| {
                self.tasks
                    .get(*b)
                    .is_some_and(|other| other.status != TaskStatus::Completed)
            })
            .collect()
    }

    pub fn tasks_in_group(&self, group_id: &GroupId) -> Vec<&Task> {
        self.tasks
            .values()
            .filter(|t| t.group_id.as_ref() == Some(group_id))
            .collect()
    }
}
