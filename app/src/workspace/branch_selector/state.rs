use chrono::DateTime;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use cuteui::elements::{ClippedScrollStateHandle, ScrollStateHandle, UniformListState};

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
    /// 最近多条提交记录（不包含纯图形行）
    pub recent_commits: Vec<CommitInfo>,
    /// 所有图形行数据（包括纯图形行），用于绘制连续的分支图
    pub graph_lines: Vec<String>,
    /// 每个提交在 graph_lines 中的行索引，用于对齐图形与提交信息
    pub commit_row_indices: Vec<usize>,
    /// 领先主分支的提交数
    pub ahead: u32,
    /// 落后主分支的提交数
    pub behind: u32,
}

/// 提交信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitInfo {
    /// 提交hash（纯图形行为空）
    pub hash: String,
    /// 提交消息（纯图形行为空）
    pub message: String,
    /// 作者名称（纯图形行为空）
    pub author: String,
    /// 作者邮箱（纯图形行为空）
    pub author_email: String,
    /// 提交时间（纯图形行为当前时间）
    /// 使用本地时区，确保显示正确的时间
    pub timestamp: DateTime<chrono::Local>,
    /// 分支图形行（用于显示类似IDEA的分支图线）
    /// 存储 git log --graph 输出的图形部分（*、|、\、/ 等字符）
    pub graph_line: Option<String>,
    /// 是否为合并提交（有多个父提交）
    pub is_merge: bool,
    /// git 装饰引用（分支/标签），如 ["HEAD -> main", "origin/main", "tag: v1.0"]
    pub refs: Vec<String>,
    /// 是否为当前检出分支的 HEAD 提交（refs 中包含 HEAD 标记）
    pub is_head: bool,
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
    /// 是否为二进制文件（如图片）
    pub is_binary: bool,
    /// 图片本地文件路径（工作区图片）
    pub image_local_path: Option<String>,
}

/// 文件历史记录项
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileHistoryEntry {
    /// 提交hash
    pub hash: String,
    /// 提交消息
    pub message: String,
    /// 作者名称
    pub author: String,
    /// 提交时间
    pub timestamp: DateTime<chrono::Local>,
}

/// 右键菜单类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContextMenuType {
    /// 分支列表菜单
    Branch,
    /// 提交列表菜单
    Commit,
    /// 文件列表菜单
    File,
}

/// 右键菜单项
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContextMenuItem {
    // === 分支菜单项 ===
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

    // === 提交菜单项 ===
    /// 查看提交详情
    ViewCommitDetails,
    /// 从此提交创建分支
    CreateBranchFromCommit,
    /// 重置到此提交
    ResetToCommit,
    /// 复制提交哈希
    CopyCommitHash,
    /// Cherry Pick
    CherryPick,

    // === 文件菜单项 ===
    /// 查看 Diff
    ViewDiff,
    /// 在编辑器中打开
    OpenInEditor,
    /// 复制文件路径
    CopyFilePath,
    /// 查看文件历史
    ViewFileHistory,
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
    /// 右键菜单类型
    pub context_menu_type: ContextMenuType,
    /// 右键菜单目标分支索引
    pub context_menu_target_index: Option<usize>,
    /// 右键菜单目标提交索引
    pub context_menu_commit_index: Option<usize>,
    /// 右键菜单目标文件索引
    pub context_menu_file_index: Option<usize>,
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
    /// 文件历史视图是否打开
    pub file_history_open: bool,
    /// 文件历史记录
    pub file_history: Vec<FileHistoryEntry>,
    /// 文件历史视图标题（文件路径）
    pub file_history_title: Option<String>,
    /// 文件历史滚动状态
    pub file_history_scroll_state: ClippedScrollStateHandle,
    /// 创建分支弹窗是否打开
    pub create_branch_modal_open: bool,
    /// 创建分支的base ref（提交hash或分支名）
    pub create_branch_base_ref: Option<String>,
    /// 创建分支的输入名称
    pub create_branch_input: String,
    /// 提交列表虚拟化滚动状态
    pub commit_list_state: UniformListState,
    /// 提交列表 Scrollable 滚动状态
    pub commit_scroll_state: ScrollStateHandle,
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
            context_menu_type: ContextMenuType::Branch,
            context_menu_target_index: None,
            context_menu_commit_index: None,
            context_menu_file_index: None,
            repo_path: None,
            current_branch: None,
            branch_scroll_state: ClippedScrollStateHandle::default(),
            detail_scroll_state: ClippedScrollStateHandle::default(),
            file_scroll_state: ClippedScrollStateHandle::default(),
            diff_scroll_state: ClippedScrollStateHandle::default(),
            file_history_open: false,
            file_history: Vec::new(),
            file_history_title: None,
            file_history_scroll_state: ClippedScrollStateHandle::default(),
            create_branch_modal_open: false,
            create_branch_base_ref: None,
            create_branch_input: String::new(),
            commit_list_state: UniformListState::new(),
            commit_scroll_state: ScrollStateHandle::default(),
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

    /// 打开分支右键菜单
    pub fn open_branch_context_menu(&mut self, x: f32, y: f32, branch_index: usize) {
        if branch_index < self.branches.len() {
            self.context_menu_open = true;
            self.context_menu_position = (x, y);
            self.context_menu_type = ContextMenuType::Branch;
            self.context_menu_target_index = Some(branch_index);
            self.context_menu_commit_index = None;
            self.context_menu_file_index = None;
        }
    }

    /// 打开提交右键菜单
    pub fn open_commit_context_menu(&mut self, x: f32, y: f32, commit_index: usize) {
        self.context_menu_open = true;
        self.context_menu_position = (x, y);
        self.context_menu_type = ContextMenuType::Commit;
        self.context_menu_target_index = None;
        self.context_menu_commit_index = Some(commit_index);
        self.context_menu_file_index = None;
    }

    /// 打开文件右键菜单
    pub fn open_file_context_menu(&mut self, x: f32, y: f32, file_index: usize) {
        if file_index < self.changed_files.len() {
            self.context_menu_open = true;
            self.context_menu_position = (x, y);
            self.context_menu_type = ContextMenuType::File;
            self.context_menu_target_index = None;
            self.context_menu_commit_index = None;
            self.context_menu_file_index = Some(file_index);
        }
    }

    /// 关闭右键菜单
    pub fn close_context_menu(&mut self) {
        self.context_menu_open = false;
        self.context_menu_target_index = None;
        self.context_menu_commit_index = None;
        self.context_menu_file_index = None;
    }

    /// 打开文件历史视图
    pub fn open_file_history(&mut self, file_path: String, history: Vec<FileHistoryEntry>) {
        self.file_history_open = true;
        self.file_history_title = Some(file_path);
        self.file_history = history;
    }

    /// 关闭文件历史视图
    pub fn close_file_history(&mut self) {
        self.file_history_open = false;
        self.file_history_title = None;
        self.file_history.clear();
    }

    /// 打开创建分支弹窗
    pub fn open_create_branch_modal(&mut self, base_ref: String) {
        self.create_branch_modal_open = true;
        self.create_branch_base_ref = Some(base_ref);
        self.create_branch_input.clear();
    }

    /// 关闭创建分支弹窗
    pub fn close_create_branch_modal(&mut self) {
        self.create_branch_modal_open = false;
        self.create_branch_base_ref = None;
        self.create_branch_input.clear();
    }

    /// 更新创建分支输入
    pub fn update_create_branch_input(&mut self, input: String) {
        self.create_branch_input = input;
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

    /// 获取右键菜单目标提交
    pub fn context_menu_commit(&self) -> Option<&CommitInfo> {
        self.selected_branch_index
            .and_then(|branch_idx| self.branches.get(branch_idx))
            .and_then(|branch| {
                self.context_menu_commit_index
                    .and_then(|commit_idx| branch.recent_commits.get(commit_idx))
            })
    }

    /// 获取右键菜单目标文件
    pub fn context_menu_file(&self) -> Option<&ChangedFile> {
        self.context_menu_file_index
            .and_then(|idx| self.changed_files.get(idx))
    }

    /// 获取可用的右键菜单项
    pub fn available_context_menu_items(&self) -> Vec<ContextMenuItem> {
        let mut items = Vec::new();

        match self.context_menu_type {
            ContextMenuType::Branch => {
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
            }
            ContextMenuType::Commit => {
                items.push(ContextMenuItem::ViewCommitDetails);
                items.push(ContextMenuItem::CreateBranchFromCommit);
                items.push(ContextMenuItem::CopyCommitHash);
                items.push(ContextMenuItem::CherryPick);
                items.push(ContextMenuItem::ResetToCommit);
            }
            ContextMenuType::File => {
                items.push(ContextMenuItem::ViewDiff);
                items.push(ContextMenuItem::OpenInEditor);
                items.push(ContextMenuItem::CopyFilePath);
                items.push(ContextMenuItem::ViewFileHistory);
            }
        }

        items
    }
}
