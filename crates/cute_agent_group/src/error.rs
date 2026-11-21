//! 契约层与落盘层的错误类型。
//!
//! 所有变体的 `Display` 都是**可直接给用户看的中文**，不是给日志凑的英文——
//! R-3「静默失败零容忍」要求拒绝时必须给可见原因，原因文本就是这里生成的。

/// 契约不变量被违反（构造、改名、加成员、加依赖边等）。
#[derive(thiserror::Error, Debug, Clone, PartialEq, Eq)]
pub enum ContractError {
    #[error("{field} 不能为空")]
    Empty { field: &'static str },

    #[error("{field} 长度 {len} 超出上限 {max}")]
    TooLong {
        field: &'static str,
        len: usize,
        max: usize,
    },

    #[error("{field} 标识非法（空或超长）：{value}")]
    BadId { field: &'static str, value: String },

    #[error("群成员已达上限 {max}，请先移出成员再加")]
    MembersFull { max: usize },

    #[error("座位已达上限 {max}，请先收起座位再加")]
    SeatsFull { max: usize },

    #[error("这个 agent 不在群里")]
    NotMember,

    #[error("任务 {id} 不存在")]
    UnknownTask { id: String },

    #[error("不能给任务挂自己依赖自己")]
    SelfDependency,

    #[error("头像内容非法：{reason}")]
    BadAvatar { reason: &'static str },
}

/// 落盘层的失败。`Display` 同样面向用户。
#[derive(thiserror::Error, Debug)]
pub enum StorageError {
    #[error("协作数据落点不得在 agent 配置目录（.claude/.qoder/.cwork）内：{path}")]
    InsideAgentConfig { path: String },

    #[error("存档名非法（不许带路径分隔或 `..`）：{name}")]
    IllegalFilename { name: String },

    #[error("{context}失败：{reason}")]
    Io { context: String, reason: String },

    #[error("该存档正被同进程另一实例持有，写所有权已按路径仲裁：{path}")]
    Busy { path: String },

    #[error("存档已被隔离（坏档），显式确认前禁止覆盖写：{backup}")]
    Quarantined { backup: String },
}
