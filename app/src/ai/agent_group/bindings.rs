//! 会话角色绑定的按面板登记（U3b）。
//!
//! **为什么要有这张表**：`role_name` 此前只活在一次启动的参数里——Path A 由 CLI `--role`
//! 解析成 `Persona` 塞进 `AgentDriver`，Path B 由 `StartAgentExecutionMode::Local.role_name`
//! 传进 `local_harness_launch` 就再也往下不传了。于是所有构造点只能硬写 `None`
//! （`start_agent.rs`、`run_agents.rs` 共 5 处），整条注入链与注入说明 banner 都不可达。
//! 这张表就是那个缺失的**生产者**：启动时把角色名按面板记下来，供子代理继承与后续消费。
//!
//! **为什么按 `terminal_view_id` 存，而不是挂现成的对象**（两条都是实测排除）：
//! - 挂 `CLIAgentSession`：它只由命令探测（`terminal/view.rs`）或插件上报创建，
//!   **块一结束就被 `remove_session` 删掉**，而 driver 起的 run 可能根本没有它。
//! - 只挂 `AIConversation`：`app/src/ai/agent_sdk/` 下没有任何 `start_new_conversation`
//!   /`enter_agent_view` 调用，Path A 的新 run **没有本地会话行**，写了也没人读得到。
//!
//! **为什么每次启动都写（带角色 bind、不带 clear），而不是只 bind**：陈旧向量**不是**
//! `EntityId` 被复用——`EntityId` 是全局单调计数器（`panelui_core/src/core/entity.rs:19-23`
//! 只有 `fetch_add`，没有 free list/generation），一个进程内永不重复。真正的向量是
//! **同一个活着的面板承载了后一次启动**：面板的 id 一辈子不变，包括它内部 shell 重启。
//! 所以让绑定永远等于**当前这一次启动**的选择即可——不依赖任何复验凭证，也不会把上一轮
//! 的角色串给下一轮。（`agent_status.rs` 里 latch 那套 `ProbeBlockRef` 复验 + TTL 是为
//! 「主体已被删除、还要证明过去那一轮」设计的，语义不同，这里不该照抄。）
//!
//! **一条角色不跨越的边界**：Oz 内嵌子代理没有可注入的启动参数，所以继承在那条分支被
//! 刻意跳过、也**不登记**绑定。否则会出现「表里声称绑定了角色、而这个会话的模型根本没
//! 见过它」，再往下孙辈就会把这张没验证过的脸真的注进 system prompt——那是身份洗白。
//! 要跨越这一跳需要 Oz 提示路径自己的注入通道，属独立单元。
//!
//! **忘记解绑会漏什么**：每个带角色的面板一条 `HashMap` 条目（一个整数键 + 一个短字符串），
//! 进程内不释放；键是纯整数，不会因此留住任何 view 或 PTY。**正确性不依赖解绑**——它靠的是
//! 「id 单调 + 每次启动都写」两件事；解绑只是卫生回收，别把它当安全关键钩子。
//!
//! **不持久化**：本 fork 的会话恢复被硬关（`lib.rs` 的 `should_skip_restore = … || true`），
//! 所有 pane 偏好今天都是只写不读，加 sqlite 列只会造成「绑定能扛重启」的错觉。
//! 因此「重启后绑定丢失」是 fork 级既成事实，不是本模块的缺陷。

use std::collections::HashMap;

use panelui::{Entity, EntityId, ModelContext, SingletonEntity};

/// 按面板记录的「本次启动绑定的角色名」。
///
/// 存**名字**而不是 `RoleId`：角色定义本身是文件式载体
/// （`<data_dir>/agent_group/roles/*.md`，按 frontmatter 的 `name` 逐字匹配，
/// 见 `panel_agent_group::roles_file`），全仓没有按 id 查角色的通道。存 id 会当场
/// 造出一个没人能解析的字段（R-1）。
///
/// **这个名字寻址成立的前提，由读路径兜住**（`roles_file::load_roles_dir` 的重复档收拢）：
/// 一个角色名在加载结果里最多对应一条档、且优先留的是 frontmatter 真写了 `id:` 的那条。
/// 没有这个前提会出什么事：目录里同时躺着 `代码审查.md`（老载体，无 `id:`，每次扫描
/// 现生成主键）和 `代码审查--xxxxxxxx.md`（新载体）时，名单出现两个同名角色，
/// 本表按名字解析到的那个可能没有主键——落色每次启动换脸、跨载体寻址指错角色。
/// 因此改这张表的查找语义之前，先确认那边仍是「同名只留一条」，别在两侧各修一半。
pub struct SessionRoleModel {
    bindings: HashMap<EntityId, SessionBinding>,
}

struct SessionBinding {
    persona: Option<String>,
    display_key: String,
}

impl SessionRoleModel {
    /// 由 `ctx.add_singleton_model` 调用。不订阅任何事件：这张表只在「启动」和「面板卸载」
    /// 两个时刻被显式读写，没有需要跟随的事件流。
    pub fn new(_ctx: &mut ModelContext<Self>) -> Self {
        Self {
            bindings: HashMap::default(),
        }
    }

    /// 记录一次启动的角色绑定。`None` 必须**清除**旧值，而不是留着——
    /// 否则同一面板的第二轮无角色会话会顶着上一轮的角色名。
    pub fn record(&mut self, terminal_view_id: EntityId, role_name: Option<String>) {
        match role_name {
            Some(name) if !name.trim().is_empty() => {
                self.bindings.insert(
                    terminal_view_id,
                    SessionBinding {
                        persona: Some(name.clone()),
                        display_key: name,
                    },
                );
            }
            // 空串同样按「没绑定」处理：角色名来自用户输入，空值不该变成一张没有名字的脸。
            _ => {
                self.bindings.remove(&terminal_view_id);
            }
        }
    }

    /// Register the sidebar label for an existing session without changing its persona.
    pub fn record_display_binding(&mut self, terminal_view_id: EntityId, key: String) {
        let binding = self
            .bindings
            .entry(terminal_view_id)
            .or_insert_with(|| SessionBinding {
                persona: None,
                display_key: String::new(),
            });
        binding.display_key = key;
    }

    /// Return the role from the parent session's launch, for persona inheritance.
    pub fn inheritable_role_for(&self, terminal_view_id: EntityId) -> Option<String> {
        self.bindings.get(&terminal_view_id)?.persona.clone()
    }

    /// Return the binding key used by the sidebar and tab badge.
    pub fn role_for(&self, terminal_view_id: EntityId) -> Option<String> {
        self.bindings
            .get(&terminal_view_id)
            .map(|binding| binding.display_key.clone())
    }

    /// 当前在册的全部 `(面板, 认领键)`。名单侧算「某 agent 名下已占几个座位」要用它——
    /// 另一候选 `CLIAgentSessionsModel` 只由插件上报或命令探测生产，driver 起的 run
    /// 常常不在册（见文件头），拿它数座位会系统性少数。
    pub fn bindings(&self) -> Vec<(EntityId, String)> {
        self.bindings
            .iter()
            .map(|(id, binding)| (*id, binding.display_key.clone()))
            .collect()
    }

    /// 面板**永久关闭**时清掉登记。调用点必须只在 `DetachType::Closed` 走这里：
    /// `HiddenForClose` 是 undo-close 会经过的路径、`Moved` 是跨窗口移动，两者会话都还活着，
    /// 误清会让角色在「关标签再撤销」之后凭空消失（仓库约定见 `terminal_manager.rs:35-36`）。
    pub fn unbind(&mut self, terminal_view_id: EntityId) {
        self.bindings.remove(&terminal_view_id);
    }

    #[doc(hidden)]
    pub fn probe_binding_count(&self) -> usize {
        self.bindings.len()
    }

    #[doc(hidden)]
    pub fn probe_binding_keys(&self) -> Vec<String> {
        self.bindings
            .values()
            .map(|binding| binding.display_key.clone())
            .collect()
    }
}

impl Entity for SessionRoleModel {
    type Event = ();
}

impl SingletonEntity for SessionRoleModel {}
