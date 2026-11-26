//! 「工作群」能力在 app 侧的接入点：角色定义的装载与注入方式判定。
//!
//! 这里刻意只做两件**没有 UI 也能成立**的事：
//!
//! 1. **装载角色**：角色来自 `data_dir()/agent_group/roles/*.md`（载体与解析在
//!    `cute_agent_group::roles_file`，契约校验在 `cute_agent_group::contract`）。
//!    文件形态就是生产者——不用先做角色管理 UI，也就不会出现「UI 上有字段但没人能写」
//!    那类空转（本仓最贵的一次方法论错误就是这么来的）。
//! 2. **判定注入方式**：同一个 persona 在不同 harness 上的可达性差别很大，判定必须
//!    单点（见 [`persona`]），两条起会话的路径都消费同一个结论，不在各处各写一遍。
//!
//! 注意 `data_dir()` 在 macOS 上可能给出**相对路径**（`cute_core/src/paths.rs:103-104`
//! 自己有 TODO 承认这点），所以这里返回的路径一律先 canonicalize 再用；头像之类要喂给
//! 渲染层的更是要规范成绝对路径，否则同一个角色在两次启动里解析到不同位置。

pub(crate) mod bindings;
pub(crate) mod persona;

use std::path::PathBuf;

use cute_agent_group::Role;

/// 角色定义目录：`<data_dir>/agent_group/roles`。
pub(crate) fn roles_dir() -> PathBuf {
    let dir = cute_core::paths::data_dir()
        .join("agent_group")
        .join("roles");
    // 相对路径在这里就钉死成绝对路径；拿不到（目录还不存在且父链不可解析）时原样返回，
    // 由装载函数按「目录不存在 = 空结果」处理。
    dunce::canonicalize(&dir).unwrap_or(dir)
}

/// 群定义目录：`<data_dir>/agent_group/groups`。
pub(crate) fn groups_dir() -> PathBuf {
    let dir = cute_core::paths::data_dir()
        .join("agent_group")
        .join("groups");
    dunce::canonicalize(&dir).unwrap_or(dir)
}

/// 一次按名字查群的结果。三种都要能给出**可读的下一步**，不许只回 `None`。
pub(crate) enum GroupLookup {
    Found(cute_agent_group::Group),
    /// 名字不在名单里——附带现有可选名字，用户能立刻看出是拼错了还是没建过。
    NotFound {
        available: Vec<String>,
    },
    /// 目录里有文件被拒（frontmatter 写坏了）。这时**不能**当成「没有群」，
    /// 否则用户的群管理入口会静默落到「空列表」那条路上。
    Broken {
        reasons: Vec<String>,
    },
}

/// 按 `name` 精确查群。
pub(crate) fn lookup_group(name: &str) -> GroupLookup {
    let outcome = cute_agent_group::groups_file::load_groups_dir(&groups_dir());
    if let Some(group) = outcome.groups.iter().find(|g| g.display_name == name) {
        return GroupLookup::Found(group.clone());
    }
    if !outcome.errors.is_empty() {
        return GroupLookup::Broken {
            reasons: outcome
                .errors
                .iter()
                .map(|error| error.reason.clone())
                .collect(),
        };
    }
    let mut available: Vec<String> = outcome
        .groups
        .iter()
        .map(|group| group.display_name.clone())
        .collect();
    available.sort();
    GroupLookup::NotFound { available }
}

/// 一次按名字查角色的结果。三种都要能给出**可读的下一步**，不许只回 `None`。
pub(crate) enum RoleLookup {
    Found(Role),
    /// 名字不在名单里——附带现有可选名字，用户能立刻看出是拼错了还是没建过。
    /// 不单独存「请求的名字」：调用方本来就握着它，多一份只会产生没人读的死字段。
    NotFound {
        available: Vec<String>,
    },
    /// 目录里有文件被拒（frontmatter 写坏了）。这时**不能**当成「没有角色」，
    /// 否则用户的 `--role 审查` 会静默落到「没有 persona」那条路上。
    Broken {
        reasons: Vec<String>,
    },
}

/// 按 `name` 精确查角色。
pub(crate) fn lookup_role(name: &str) -> RoleLookup {
    let outcome = cute_agent_group::roles_file::load_roles_dir(&roles_dir());
    if let Some(role) = outcome.roles.iter().find(|role| role.name == name) {
        return RoleLookup::Found(role.clone());
    }
    if !outcome.errors.is_empty() {
        return RoleLookup::Broken {
            reasons: outcome
                .errors
                .iter()
                .map(|error| error.to_string())
                .collect(),
        };
    }
    let mut available: Vec<String> = outcome.roles.iter().map(|role| role.name.clone()).collect();
    available.sort();
    RoleLookup::NotFound { available }
}
