use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use warpui::elements::ClippedScrollStateHandle;

/// 分支信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BranchInfo {
    /// 分支名称（不含远端前缀）
    pub name: String,
    /// 完整分支名称（含远端前缀，如 origin/main）
    pub full_name: String,
    /// 是否当前分支
    pub is_current: bool,
    /// 是否远程分支
    pub is_remote: bool,
    /// 远端名称（如 origin, upstream），本地分支为 None
    pub remote_name: Option<String>,
    /// 最后提交信息
    pub last_commit: Option<CommitInfo>,
    /// 最近多条提交记录（最多10条）
    pub recent_commits: Vec<CommitInfo>,
    /// 领先主分支的提交数
    pub ahead: u32,
    /// 落后主分支的提交数
    pub behind: u32,
}

/// 提交信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitInfo {
    /// 提交hash
    pub hash: String,
    /// 提交消息
    pub message: String,
    /// 作者名称
    pub author: String,
    /// 作者邮箱
    pub author_email: String,
    /// 提交时间
    pub timestamp: DateTime<Utc>,
    /// 分支图形行（用于显示类似IDEA的分支图线）
    /// 存储 git log --graph 输出的图形部分（*、|、\、/ 等字符）
    pub graph_line: Option<String>,
}

/// 文件改动状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileStatus {
    /// 修改
    Modified,
    /// 新增
    Added,
    /// 删除
    Deleted,
    /// 重命名
    Renamed,
}

impl FileStatus {
    /// 获取状态显示字符
    pub fn as_char(&self) -> char {
        match self {
            FileStatus::Modified => 'M',
            FileStatus::Added => 'A',
            FileStatus::Deleted => 'D',
            FileStatus::Renamed => 'R',
        }
    }
}

/// 改动文件信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangedFile {
    /// 文件路径
    pub path: String,
    /// 改动状态
    pub status: FileStatus,
    /// 新增行数
    pub additions: u32,
    /// 删除行数
    pub deletions: u32,
}

/// Diff差异块
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffHunk {
    /// 旧文件起始行号
    pub old_start: u32,
    /// 旧文件行数
    pub old_count: u32,
    /// 新文件起始行号
    pub new_start: u32,
    /// 新文件行数
    pub new_count: u32,
    /// 差异内容
    pub lines: Vec<DiffLine>,
}

/// Diff行
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffLine {
    /// 行类型
    pub line_type: DiffLineType,
    /// 行内容
    pub content: String,
    /// 旧行号（如果有）
    pub old_line: Option<u32>,
    /// 新行号（如果有）
    pub new_line: Option<u32>,
}

/// Diff行类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffLineType {
    /// 上下文行（未改动）
    Context,
    /// 删除行
    Delete,
    /// 新增行
    Add,
}

/// 文件Diff内容
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileDiff {
    /// 文件路径
    pub file_path: String,
    /// 旧版本内容
    pub old_content: Option<String>,
    /// 新版本内容
    pub new_content: Option<String>,
    /// 差异块列表
    pub hunks: Vec<DiffHunk>,
}

/// 右键菜单项
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContextMenuItem {
    /// 切换到此分支
    SwitchToBranch,
    /// 合并到当前分支
    MergeIntoCurrent,
    /// 从当前分支合并
    MergeFromCurrent,
    /// 创建新分支
    CreateNewBranch,
    /// 删除分支
    DeleteBranch,
    /// 在浏览器中查看
    ViewInBrowser,
}

/// 分支选择器状态
#[derive(Clone)]
pub struct BranchSelectorState {
    /// 分支列表
    pub branches: Vec<BranchInfo>,
    /// 选中的分支索引
    pub selected_branch_index: Option<usize>,
    /// 选中的提交索引（在当前分支的 recent_commits 中）
    pub selected_commit_index: Option<usize>,
    /// 改动文件列表
    pub changed_files: Vec<ChangedFile>,
    /// 选中的文件索引
    pub selected_file_index: Option<usize>,
    /// Diff视图是否打开
    pub diff_viewer_open: bool,
    /// 当前Diff内容
    pub current_diff: Option<FileDiff>,
    /// 右键菜单是否打开
    pub context_menu_open: bool,
    /// 右键菜单位置
    pub context_menu_position: (f32, f32),
    /// 右键菜单目标分支索引
    pub context_menu_target_index: Option<usize>,
    /// 仓库路径
    pub repo_path: Option<PathBuf>,
    /// 当前分支名称
    pub current_branch: Option<String>,
    /// 分支列表滚动状态（左栏）
    pub branch_scroll_state: ClippedScrollStateHandle,
    /// 分支详情滚动状态（中栏）
    pub detail_scroll_state: ClippedScrollStateHandle,
    /// 文件列表滚动状态（右栏）
    pub file_scroll_state: ClippedScrollStateHandle,
    /// Diff视图滚动状态
    pub diff_scroll_state: ClippedScrollStateHandle,
}

impl Default for BranchSelectorState {
    fn default() -> Self {
        Self::new()
    }
}

impl BranchSelectorState {
    /// 创建新的状态
    pub fn new() -> Self {
        Self {
            branches: Vec::new(),
            selected_branch_index: None,
            selected_commit_index: None,
            changed_files: Vec::new(),
            selected_file_index: None,
            diff_viewer_open: false,
            current_diff: None,
            context_menu_open: false,
            context_menu_position: (0.0, 0.0),
            context_menu_target_index: None,
            repo_path: None,
            current_branch: None,
            branch_scroll_state: ClippedScrollStateHandle::default(),
            detail_scroll_state: ClippedScrollStateHandle::default(),
            file_scroll_state: ClippedScrollStateHandle::default(),
            diff_scroll_state: ClippedScrollStateHandle::default(),
        }
    }

    /// 选择分支
    pub fn select_branch(&mut self, index: usize) {
        if index < self.branches.len() {
            self.selected_branch_index = Some(index);
            self.selected_commit_index = None;
            self.changed_files.clear();
            self.selected_file_index = None;
        }
    }

    /// 选择提交
    pub fn select_commit(&mut self, index: usize) {
        self.selected_commit_index = Some(index);
        self.changed_files.clear();
        self.selected_file_index = None;
    }

    /// 选择文件
    pub fn select_file(&mut self, index: usize) {
        if index < self.changed_files.len() {
            self.selected_file_index = Some(index);
        }
    }

    /// 打开Diff视图
    pub fn open_diff_viewer(&mut self, diff: FileDiff) {
        self.diff_viewer_open = true;
        self.current_diff = Some(diff);
    }

    /// 关闭Diff视图
    pub fn close_diff_viewer(&mut self) {
        self.diff_viewer_open = false;
        self.current_diff = None;
    }

    /// 打开右键菜单
    pub fn open_context_menu(&mut self, x: f32, y: f32, branch_index: usize) {
        if branch_index < self.branches.len() {
            self.context_menu_open = true;
            self.context_menu_position = (x, y);
            self.context_menu_target_index = Some(branch_index);
        }
    }

    /// 关闭右键菜单
    pub fn close_context_menu(&mut self) {
        self.context_menu_open = false;
        self.context_menu_target_index = None;
    }

    /// 获取选中的分支
    pub fn selected_branch(&self) -> Option<&BranchInfo> {
        self.selected_branch_index
            .and_then(|idx| self.branches.get(idx))
    }

    /// 获取右键菜单目标分支
    pub fn context_menu_target(&self) -> Option<&BranchInfo> {
        self.context_menu_target_index
            .and_then(|idx| self.branches.get(idx))
    }

    /// 获取可用的右键菜单项
    pub fn available_context_menu_items(&self) -> Vec<ContextMenuItem> {
        let mut items = Vec::new();

        if let Some(target) = self.context_menu_target() {
            // 当前分支不显示切换选项
            if !target.is_current {
                items.push(ContextMenuItem::SwitchToBranch);
            }

            // 当前分支不显示合并选项
            if !target.is_current {
                items.push(ContextMenuItem::MergeIntoCurrent);
            }

            // 总是可以创建新分支
            items.push(ContextMenuItem::CreateNewBranch);

            // 当前分支不能删除
            if !target.is_current {
                items.push(ContextMenuItem::DeleteBranch);
            }

            // 远程分支可以在浏览器中查看
            if target.is_remote {
                items.push(ContextMenuItem::ViewInBrowser);
            }
        }

        items
    }
}
