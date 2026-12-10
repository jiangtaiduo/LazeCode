# LazeCode

一个快速、原生的 macOS 编辑器、Git 客户端和终端 —— 完全使用 Rust 编写。

LazeCode 面向长时间在终端里工作的开发者：一个窗口管理多个项目，内置真正的
编辑器、源码状态与提交历史，以及绑定到项目的控制台会话。没有 WebView，没有
内嵌 JavaScript，也没有随包分发的运行时。

> 旧的 Tauri/React/Monaco 实现已在原生版本成为唯一构建目标后从工作树移除，
> 仍可从 Git 历史中找回。精确的能力矩阵与已知差距见
> [`docs/implementation-status.md`](docs/implementation-status.md)。

## 主要特性

- **原生外壳** —— `winit` + `egui-wgpu`/`wgpu`（Metal），自定义标题栏、原生
  红绿灯按钮、原生菜单栏与快捷键、由设计令牌派生的明暗主题、中英文界面。
- **工作区** —— 带控制台运行状态的项目栏、遵循 `.gitignore` 的资源管理器、
  文件监听、源码管理侧栏、命令面板（`⌘K`）、全局搜索、工作区/会话持久化。
- **编辑器** —— rope 缓冲区、增量语法高亮、标签页、撤销/重做、多行缩进、
  查找替换、Diff 视图、输入法、原子保存、编码与换行符保留。
- **Git** —— 状态（暂存/未暂存/未跟踪、行数统计、ahead/behind）、分支/标签/
  工作树、提交图、提交详情、暂存/取消暂存、提交/修补、合并、变基、拣选、
  贮藏、推送/拉取（原生传输）、重置、块级暂存与放弃。
- **签名自动更新** —— 启动时检查签名发布清单，下载前校验 Ed25519 签名与
  SHA-256，安装时原子替换整个 `.app` 包并保留回滚备份。
- **终端** —— 真实 PTY 会话、默认 1 万行回滚、每项目多控制台、回滚搜索、
  选择复制、括号粘贴、SGR 鼠标点击与滚轮、输入法。
- **双语界面** —— 主要界面支持英文与简体中文。

## 构建与运行

要求：macOS 13+、Rust stable（1.98+，仓库内 `rust-toolchain.toml` 已固定版本）、
Xcode Command Line Tools。

```sh
cargo run -p lazecode-app
```

测试与静态检查：

```sh
cargo test --workspace
cargo clippy --workspace --all-targets
```

构建可双击启动的 App：

```sh
./scripts/build-app.sh          # dist/LazeCode.app
./scripts/build-app.sh --debug  # 更快，未优化
./scripts/build-dmg.sh          # dist/LazeCode_<version>_<arch>.dmg
```

本地构建为 ad-hoc 签名；不配置 Apple 凭据时 Release CI 也发布 ad-hoc 版本，
配置 Developer ID 证书与公证凭据后会自动升级为签名 + 公证的发布包。

## 快捷键

| 快捷键 | 功能 |
|---|---|
| `⌘K` | 命令面板 |
| `⌘P` | 快速打开 |
| `⇧⌘F` | 全局搜索 |
| `⌘B` | 显示/隐藏侧栏 |
| `⌘J` | 显示/隐藏底部面板 |
| `⌘S` | 保存 |
| `⌘Z` / `⇧⌘Z` | 撤销 / 重做 |
| `⌘F` | 编辑器内查找 |
| `⌘W` | 关闭标签 |
| `⌘,` | 设置 |
| `⌘+` / `⌘-` / `⌘0` | 放大 / 缩小 / 重置 |
| `⌘Q` | 退出（有未保存修改时拦截） |

## 架构

| crate | 职责 |
|---|---|
| `lazecode-core` | 项目、标签、设置、布局、命令、持久化 |
| `lazecode-fs` | 文件树、编码感知 IO、搜索、监听 |
| `lazecode-text` | rope 文档、撤销、语法缓存、Diff 模型 |
| `lazecode-git` | `gix` 读写 porcelain 子集 |
| `lazecode-terminal` | PTY 生命周期、VT 网格、快照、输入/搜索 |
| `lazecode-ui` | 设计令牌、控件、视图、浮层 |
| `lazecode-app` | winit/egui-wgpu 外壳、事件路由、后台任务 |

目标架构：[`docs/design/architecture.md`](docs/design/architecture.md)。
本轮实现范围与明确的未实现项：
[`docs/implementation-status.md`](docs/implementation-status.md)。

## 配置

- 设置：`~/Library/Application Support/LazeCode/settings.toml`
- 工作区/会话：`~/Library/Application Support/LazeCode/workspace.toml`

两者都是纯 TOML，可在应用退出后编辑；应用以原子方式写回。

## 当前状态

这是可工作的原生版本。编辑器、终端、Git 读写（含分支比较、worktree、
stash 与原生 push/pull）、LSP 客户端和签名更新器均已实现，详见
[`docs/implementation-status.md`](docs/implementation-status.md)。已知缺口：
本地与无 Apple 凭据的发布为 ad-hoc 签名（配置凭据后自动签名与公证）、只发布 Apple Silicon
构建、TS/JS/JSON/CSS/HTML 仅语法高亮（不启动语言服务器）、远程 LFS 与
交互式 rebase 仍走 porcelain、终端仍通过 egui 绘制单元格而非自研 GPU 网格。

## 许可证

MIT，见 [`LICENSE`](LICENSE)。
