//! 契约层：角色 / 群 / 群消息 / 任务的数据形状与不变量。
//!
//! **这里没有座位**：`Seat` / `SeatBoard` / `SEAT_LIMIT` 已于 2026-12-06 整段删除
//! （见本模块末尾的历史说明）。「把角色摆到 dock 上」是渲染层偏好，不进契约、不落主进程
//! ——来源工程 `electron/ipc/contract.ts` 全文 grep `seat` 零命中，座位在它那边是
//! `UiStore.tsx` 的 localStorage。本层的身份只有两件事：**角色**（独立实体，主键与 agent 无关）
//! 与**群**（一条数据 + 一个工作目录）。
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
/// 群消息正文上限（**本仓新定的线，来源工程没有**：panel-bk 的群 feed 不落正文，
/// 只落 `previewOf(entry)` 的会话摘要，所以它不需要这个常量）。
/// 定在这里是为了让「一行一条」的 JSONL 载体有可证明的上界：
/// `> ROLE_PERSONA_MAX(8_000)` 与注入块上限 16_000，消息不会因为比人设短而被截。
pub const GROUP_MESSAGE_MAX: usize = 32_000;
/// 单条线程（= 一个群）允许的消息条数上限。**超限是拒绝写入并报可见原因，不是截断历史**——
/// 静默环形丢弃等于把「群里说过什么」变成取决于缓冲区大小，那是第二份真相。
/// 收缩策略（归档/滚动）属产品裁定，见契约层 `messages_file` 的头注释。
pub const THREAD_MESSAGE_CAP: usize = 5_000;
/// 任务标题上限。
pub const TASK_TITLE_MAX: usize = 200;
/// 任务详情上限。
pub const TASK_DETAIL_MAX: usize = 8_000;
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

/// 身份键：`(agent, role)` 这一对「谁」。它**不是座位**——没有生命周期、不落盘、
/// 不参与任何寻址，唯一用途是给同一个 `(agent, role)` 组合算出一个**稳定**的显示色，
/// 所以页签、岛、头像必须共用这一个函数算，不许各自拼（各自拼必然漂移）。
/// 角色是独立实体：`role_id` 可以是 `None`（该会话没挂角色），此时键尾是空段，
/// 色也随之变化——那不是同一个「谁」，这是预期语义。
pub fn identity_key(agent_id: &str, role_id: Option<&str>) -> String {
    format!("{agent_id}::{}", role_id.unwrap_or_default())
}

/// 按身份稳定落色。身份键变化（换了角色、或摘掉角色）时色随之变化，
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

            /// 由调用方已有的稳定字符串构造（外部种档方的 `id:` 段、`claude::审查` 这类
            /// 历史身份键形态都走这里），同样过校验。
            pub fn build(value: impl Into<String>) -> Result<Self, ContractError> {
                Self::try_from(value.into())
            }

            /// 借用形态。
            pub fn as_str(&self) -> &str {
                &self.0
            }

            /// 外部系统（上游种档方）已校验过的键直存。**不经 `try_from` 校验**，
            /// 仅供测试造数与跨系统导入使用；本仓写入路径一律走 `build`/`generate`。
            pub fn from_raw(value: impl Into<String>) -> Self {
                Self(value.into())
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
string_id!(MessageId, "群消息");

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
    /// magpie 路由组 ID（可选）
    pub magpie_route: Option<String>,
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
    /// magpie 路由组 ID（可选，用于指定该角色通过哪个代理路由发送请求）
    pub magpie_route: Option<String>,
    /// 自定义会话名称（可选），用于覆盖左侧名单行显示的默认角色名。
    /// 用户手动修改后会话标题后，此字段会被设置并持久化。
    pub session_name: Option<String>,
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
            magpie_route: input.magpie_route,
            session_name: None,
            builtin: input.builtin,
            created_at: at,
            updated_at: at,
        })
    }

    /// patch 语义：只改传入的字段，**id 永不换**（会话与绑定都按 id 指向它，
    /// 换 id 等于换一个人——来源工程 `store.ts:569 updateRole(id, patch)` 同口径）。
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

    /// 设模型名（`None` = 清除）。载体写侧另有「不能含换行或冒号」校验
    /// （roles_file.rs），这里不复制——落盘失败会以可见原因被拒。
    pub fn set_model(&mut self, model: Option<String>) -> Result<(), ContractError> {
        if let Some(model) = model.as_deref() {
            check_len("模型名", model, MODEL_NAME_MAX)?;
        }
        self.model = model;
        self.updated_at = now_millis();
        Ok(())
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

/// 工作群。**没有 `thread_id` 字段**（[`Group::thread_id`] 是它的读出口）：
/// 一群一条共享上下文由 `id` 承担，再存一份等于自造第二处真相，还会开出
/// `thread_id != id` 这个非法态。来源工程同样把 `threadId` 钉成 `group.id`
/// （`store.ts:357` 建群、`store.ts:378` 导入、`groupFile.ts:99` md 载体不落该键、
/// 解析时按 id 重建），群的消息线程一律按这个 id 寻址。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub id: GroupId,
    /// 展示名。**主键 `id` 永不随改名变化**，改名只动这里。
    pub display_name: String,
    /// 群的归属判据：realpath 后的工作目录（只在模型层判定，界面传来的 groupId 不算）。
    /// 落盘写的是用户给的那条原文，**判定一律走 [`Group::owns_cwd`] 现场归一**——
    /// 写侧归一要改 UI 的建群路径，收口见 `messages_file` 头注释与交付报告。
    pub cwd: String,
    pub members: Vec<GroupMember>,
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

    /// 这个群的共享上下文线程号 = 群主键本身（口径见 [`Group`] 的字段注释）。
    /// 群消息载体（[`crate::messages_file`]）只认这一个值寻址，
    /// 所以**改名不会把历史甩在原档名上**：路径由 id 给出，不由名字给出。
    pub fn thread_id(&self) -> &GroupId {
        &self.id
    }

    /// 群是否登记在给定的工作目录上。两边都先归一（realpath + 去尾斜杠），
    /// 所以 `/tmp` 与 `/private/tmp`、大小写不敏感卷上的 `Panel` 与 `panel`
    /// 都判为同一处——这是**实测过的真实数据**，不是假想：
    /// `前端小组` 与 `单人组` 的 `cwd` 分别是 `…/Study/Panel` 与 `…/Study/panel`，
    /// `stat -f "%i"` 确认同一 inode，字符串判等会给两个、realpath 判定给一个。
    pub fn owns_cwd(&self, cwd: &str) -> bool {
        canonical_cwd(&self.cwd) == canonical_cwd(cwd)
    }
}

/// 工作目录归一，照来源工程 `git/repo.ts:354 sameDirectory` 的 `canon()`：
/// 去尾斜杠 → `realpath` → 再去尾斜杠；`realpath` 失败（目录还没建、无权限）
/// 退回**去尾斜杠的原串**，绝不 panic、也绝不返回空串。
///
/// 为什么必须有它：不归一时「两个群占同一目录」这件事在数据上看不出来，
/// 归属判定就退化成「看谁先被读到」。归一之后同一目录是**可判定的歧义**，
/// 可以显式报错（见 [`group_for`]），而不是静默选第一个。
pub fn canonical_cwd(raw: &str) -> String {
    fn untrail(value: &str) -> String {
        let trimmed = value.trim_end_matches('/');
        if trimmed.is_empty() {
            "/".to_owned()
        } else {
            trimmed.to_owned()
        }
    }
    let want = raw.trim();
    if want.is_empty() {
        return String::new();
    }
    match std::fs::canonicalize(want) {
        Ok(real) => untrail(&real.to_string_lossy()),
        Err(_) => untrail(want),
    }
}

/// 「这个 agent 在这个目录里算哪个群」的判定结果。
///
/// **刻意没有「取第一个命中」这一支**：旧实现 `groups.iter().find(…)` 在
/// 一个 agent 同属两群时只让读盘序第一个群拿到路由权，第二个群的接力永久失败
/// （实盘 `前端小组` / `单人组` 共含成员 `qoder`，正是这种数据）。
/// 多群命中现在是一个**必须被调用方显式处理**的状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupMatch<'a> {
    /// 唯一命中，可以给路由权。
    Found(&'a Group),
    /// 多个群同时命中（同目录 + 同成员）——**不许挑一个**。列表按载体的文件名序，
    /// 调用方必须把群名列出来报错，让用户去改群目录，而不是替用户决定。
    Ambiguous(Vec<&'a Group>),
    /// 没有任何群含这个 agent。
    None,
}

impl<'a> GroupMatch<'a> {
    /// 拿到唯一命中；歧义与未命中都给 `None`（歧义**不会**被伪装成未命中：
    /// 要区分就得显式匹配 `Ambiguous`，正是为了让调用方无法忽略它）。
    pub fn found(self) -> Option<&'a Group> {
        match self {
            GroupMatch::Found(group) => Some(group),
            GroupMatch::Ambiguous(_) | GroupMatch::None => None,
        }
    }

    /// 候选群名，供报错文案直接引用（R-3：降级必须可见）。
    pub fn names(&self) -> Vec<&'a str> {
        match self {
            GroupMatch::Found(group) => vec![group.display_name.as_str()],
            GroupMatch::Ambiguous(groups) => {
                groups.iter().map(|g| g.display_name.as_str()).collect()
            }
            GroupMatch::None => Vec::new(),
        }
    }
}

/// 归属判定，照来源工程 `runtime.ts:1013-1019 groupFor(agentId, cwd)`：
/// **判据是目录 + 成员**，不是界面传来的 groupId。
///
/// `cwd` 给 `None` 表示「会话侧拿不到工作目录」，此时退回纯成员表判定——
/// 但**仍然**保留歧义必报，绝不静默取第一个。
/// 给了 `cwd` 却没有一个群占这个目录时同样退回成员表：本仓 `Group::cwd`
/// 是原样落盘的用户输入（写侧归一在 UI 路径，属第二批），若严格按
/// 「目录不匹配即无群」判，`strip_handoff_and_validate` 会走「非群会话」分支
/// 跳过同群闸——那是**放宽既有断言**，不接受。
pub fn group_for<'a, I>(groups: I, agent_id: &str, cwd: Option<&str>) -> GroupMatch<'a>
where
    I: IntoIterator<Item = &'a Group>,
{
    let by_member: Vec<&'a Group> = groups
        .into_iter()
        .filter(|g| g.members.iter().any(|m| m.agent_id.as_str() == agent_id))
        .collect();
    if by_member.is_empty() {
        return GroupMatch::None;
    }
    if let Some(cwd) = cwd {
        let here = canonical_cwd(cwd);
        let by_cwd: Vec<&'a Group> = by_member
            .iter()
            .copied()
            .filter(|g| canonical_cwd(&g.cwd) == here)
            .collect();
        match by_cwd.len() {
            1 => return GroupMatch::Found(by_cwd[0]),
            n if n > 1 => return GroupMatch::Ambiguous(by_cwd),
            _ => {}
        }
    }
    if by_member.len() == 1 {
        GroupMatch::Found(by_member[0])
    } else {
        GroupMatch::Ambiguous(by_member)
    }
}

// ---------------------------------------------------------------------------
// 群消息（共享上下文的正文，thread = 群）
// ---------------------------------------------------------------------------

/// 群里的一条消息。**消息是数据，不是进程**：它只记「谁在这个群的线程里说了什么」，
/// 起会话、找目标、跳数控制都不在这里（属第二批的运行时层）。
///
/// 口径对齐来源工程的两件事：
/// - 一条线程就是一个群（[`Group::thread_id`]），不存在第二个线程主键；
/// - 成员一律用 `agent_id` 指认（`GroupWire.members[].agentId`），
///   所以这里的 `author` 必须是群成员表里那个键，不是显示名快照。
///
/// 角色只落 `role_name` 快照、不落 `role_id`：来源工程在**会话**上存
/// `roleId` + `roleName`（`contract.ts:268-321`，注释「删了角色不该抹掉历史」），
/// 那是会话档案的事。消息这一层要的是「说的时候是谁的人设」，
/// 一个名字快照就够——多存一个 id 就多一处可能指向已删角色的悬空引用。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupMessage {
    pub id: MessageId,
    /// 归属线程 = 群主键（[`Group::thread_id`]）。落盘时与文件名必须一致，
    /// 不一致即坏行（见 `messages_file::parse_message_line`）。
    pub thread_id: GroupId,
    /// 谁说的：群成员表里的 agentId。
    pub author: AgentId,
    /// 说的时候挂的角色名快照；`None` = 没挂角色。
    pub role_name: Option<String>,
    pub body: String,
    pub created_at: i64,
}

impl GroupMessage {
    /// 一条新消息的入参（`id` / `created_at` 由这里盖，不接受调用方传，
    /// 否则时间序就成了调用方可控的东西）。
    pub fn new(
        thread_id: GroupId,
        author: AgentId,
        role_name: Option<String>,
        body: &str,
    ) -> Result<Self, ContractError> {
        let len = body.chars().count();
        if len > GROUP_MESSAGE_MAX {
            return Err(ContractError::TooLong {
                field: "群消息正文",
                len,
                max: GROUP_MESSAGE_MAX,
            });
        }
        if body.trim().is_empty() {
            return Err(ContractError::Empty {
                field: "群消息正文",
            });
        }
        Ok(Self {
            id: MessageId::generate(),
            thread_id,
            author,
            role_name,
            body: body.to_owned(),
            created_at: now_millis(),
        })
    }
}

// ---------------------------------------------------------------------------
// 座位层（已删除，OMJF-00000 改判 A）
// ---------------------------------------------------------------------------
//
// 此处原有 `Seat` / `SeatBoard` / `SeatId` / `SEAT_LIMIT` / `demote_seats_of_role`，
// 2026-12-06 整体删除。理由：
//
// 1. 零消费者——全仓引用面只有本定义、`lib.rs` 再导出、`caps_check` 自己造测试数据；
//    app 层两处命中均为注释文本（left_panel.rs:5920、tasks_file.rs:5），无一处真调用。
//    正是 plan.md R-1 点名的「只写不读死层」，`tasks_file.rs:5` 甚至已把它当反面教材写进注释。
// 2. 接线它等于造第二处真相——座位语义（钉住 + 手动序）在左栏已有完整链路：
//    `roster_order.json` / `roster_pins.json` 落盘（data_dir()/agent_group/），
//    load→render→drag/pin 写回→probe 验收全通；而 SeatBoard 连落盘载体都没有。
//    plan.md D2 已拍「座位只是 UI 偏好层，身份真源在会话 roleId，避免两处真相」。
//
// 保留：`Membership`（Group::add_member 的真返回类型，与座位无关）。
// 若将来要「跨窗口共享的座位真源」，正确做法是把左栏 pins/order 迁进统一载体（改判 B），
// 而不是让两套并存。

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

    /// A task can be offered only when each prerequisite exists and is complete.
    pub fn prerequisites_complete(&self, id: &TaskId) -> bool {
        self.get(id).is_some_and(|task| {
            task.blocked_by.iter().all(|blocker| {
                self.get(blocker)
                    .is_some_and(|task| task.status == TaskStatus::Completed)
            })
        })
    }

    pub fn tasks_in_group(&self, group_id: &GroupId) -> Vec<&Task> {
        self.tasks
            .values()
            .filter(|t| t.group_id.as_ref() == Some(group_id))
            .collect()
    }
}
