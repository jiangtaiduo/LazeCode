//! Branch submenu state and the commit drawer tab enum.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchSubmenuTarget {
    LocalBranch,
    RemoteBranch,
    Tag,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BranchSubmenuState {
    pub branch_name: String,
    pub target: BranchSubmenuTarget,
    pub is_current: bool,
    pub tracking: Option<String>,
    pub source_section: &'static str,
    pub anchor: egui::Rect,
    pub selected_row: usize,
}

impl BranchSubmenuState {
    pub fn is_remote(&self) -> bool {
        self.target == BranchSubmenuTarget::RemoteBranch
    }

    pub fn is_tag(&self) -> bool {
        self.target == BranchSubmenuTarget::Tag
    }
}

/// CommitDrawer 顶部页签（稳定版 tabCommit / tabShelf + 贮藏）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommitTab {
    Commit,
    Shelf,
    /// 仅在仓库存在 stash 记录时显示。
    Stash,
}
