# Repository Guidelines

## 多会话协同、同步与桌面验收

同一仓库有多个会话或工作树时，按以下约定执行。主工作区的 `main` 是共同开发基线。
独立工作树开工前也要读取主工作区最新的 `AGENTS.md`，包括尚未提交的协作约定。

### 开工和交接

1. 用 `git worktree list` 确认主目录和其他工作树。核对 `git remote -v`、
   `git branch -vv`。本项目的 `personal/main` 对应 `guodaxia103/Concat`，
   `origin` 对应上游 `jub0t/Concat`。按仓库地址确认目标，禁止默认向上游推送。
2. 开工、整合、推送前执行 `git fetch personal main`。在各相关目录执行
   `git rev-parse HEAD`、`git status --short --branch --untracked-files=all`、
   `git diff --stat` 和 `git diff --cached --stat`。同一提交仍可能有不同功能，
   还要核对未提交、未跟踪的源码、生成依赖和运行配置。拉取失败时明确标记基线未核实。
3. 确定一名整合负责人，记录各会话的目录、基线、负责文件、在途改动和编译占用。
   经用户授权后直接跨会话协调。无法直接通信时，在主目录已忽略的
   `.concat-local/coordination/` 下按会话分别记录交接信息，开工和交接前读取。
   同一文件由一方整合，另一方交付明确的提交或补丁。避免并发改写、生成词条或暂存同一文件。
4. 优先在主目录接续开发。需要并行隔离时，从已核实的共同基线创建工作树。
   若依赖其他会话未提交的功能，先交接所需差异和新增文件，核对后再集成。
   禁止用旧副本整文件覆盖、整包套回旧 stash、强制重置或清理他人的工作树。

### 同步和提交

- 同步前先检查当前任务、暂存区和未跟踪文件。遇到本地改动，先按文件备份并校验，
  逐项区分已合入、已由新版替代、仍未合入。保留独有改动，冲突按差异合并并复测。
- 在主目录确认当前分支为 `main` 且可安全快进后执行
  `git merge --ff-only personal/main`。遇到分叉、冲突或其他会话正在写入时，
  暂停覆盖性操作，交由负责人协调。上游更新单独整合和验收。
- 只暂存本任务文件或片段，检查 `git diff --cached`、`git diff --cached --check`
  和 `git log --oneline personal/main..HEAD`。按职责分片签署，仅在用户授权且
  达到约定验收条件后推送。推送前复核远端和实际测试过的内容，新增差异必须重新验证。
- 独立树推送后，由负责人拉取并安全快进主目录，核对
  `git ls-remote personal refs/heads/main`、`personal/main` 和主目录 `HEAD`。
  其他在用工作树同步基线或列明未合入差异及负责人。不能只凭提交号相同宣布功能一致。

### 编译、启动和验收

- 同一台机器只安排一个会话组织重编译和桌面启动。先核对现有 Cargo、rustc、
  测试进程和编辑器的路径、PID 与负责人。构建、Clippy 和全量测试错峰执行。
  资源紧张时单任务、低优先级运行，监测可用内存。不要关闭或替换其他会话的进程和程序。
- 构建前确定最终整合目录，记录提交、额外补丁或文件哈希、构建配置、目标目录、
  工具链及 FFmpeg 等依赖版本。隔离构建使用独立输出目录。构建期间源码变化时，
  重新核对受影响文件并重建。Windows 命令结束后立即保存原始退出码，再读取日志。
- 对最终整合版复测重叠功能和关键操作。区分单独补丁测试、全量测试、编译和实机验收。
  清点失败、忽略和实际跳过的用例。不得用某个工作树的测试结果替另一版本背书。
- 仅由负责人从本次构建的绝对路径启动供用户体验的实例。切换版本前保护未保存工程。
  核对实际进程路径、PID、启动时间及 SHA-256 与本次产物一致，实测各会话交接的功能。
  Git 快进不会更新旧程序，禁止用历史预览版、旧快捷方式或残留进程代替新版本验收。
- 交接时报告主目录和整合目录的提交、未合入内容、测试范围、实际运行路径及验证结果。
  未完成的同步或验收明确说明，下一会话从该记录和现场核对结果继续。

## Project Structure & Module Organization

Concat is a Rust 2024 Cargo workspace rooted at `src/`. The desktop editor and
Slint UI are in `src/crates/concat`; engine capabilities are split across
crates such as `concat-core`, `concat-media`, `concat-render`, `concat-effects`,
`concat-export`, `concat-doc`, and `concat-import`. Other integrations have
separate crates. Tests live in
`src/crates/*/src` and `src/crates/*/tests`. Assets, models, scripts, docs, and
Android sources are in `assets/`, `models/`, `scripts/`, `docs/`, and
`android-native/`.

KaiPai-specific conversion code belongs under
`src/crates/concat-import/src/kaipai/` and
`src/crates/concat-host/src/kaipai/`. Keep adapter behavior isolated, reuse
native Concat interfaces, and update `docs/kaipai-import.md` when its contract
or regression procedure changes.

## Build, Test, and Development Commands

Use the pinned Rust toolchain in `src/rust-toolchain.toml` (`1.95.0`), plus
FFmpeg 7+ development libraries, CMake, and a C++ compiler. Set `FFMPEG_DIR`
if `pkg-config` cannot find FFmpeg.

```sh
cd src
cargo dev                                      # quick editor build and run
cargo run -p concat                             # normal editor run
cargo build --profile app -p concat             # shipping binary
cargo fmt --check                               # formatting
cargo clippy --all-targets -- -D warnings       # lint checks
cargo test                                      # workspace tests
```

After changing UI text, run `python3 scripts/locales.py` from the repository
root. For model changes, also run `python3 scripts/models.py --check`.

## Coding Style & Naming Conventions

Run rustfmt before committing; the repository uses a 100-column width. Follow
nearby Rust and Slint style, prefer clear small functions, and use `log::info!`,
`log::warn!`, or `log::error!` instead of printing. Use Rust `snake_case` for
functions and modules and `UpperCamelCase` for types. New source files need the
AGPL SPDX header shown in `CONTRIBUTING.md`.

## Testing Guidelines

Add focused unit or integration tests with descriptive names. No fixed coverage
threshold is defined, but behavior changes should have regression tests. Run the
full checks above before a pull request and use targeted commands such as
`cargo test -p concat-import` while iterating.

## Commit & Pull Request Guidelines

Use concise Conventional Commit-style subjects such as `feat(import): ...`,
`fix(editor): ...`, `test(kaipai): ...`, or `docs(kaipai): ...`. Sign every
commit off with `git commit -s`. A pull request should explain the change and
test steps, keep scope focused, complete the checklist in
`.github/PULL_REQUEST_TEMPLATE.md`, and pass CI on a branch rebased on `main`.

## Security & Configuration Tips

Do not commit credentials, local media, generated `target/` output, model
artifacts, or machine-specific FFmpeg paths. Keep local configuration in the
environment and review diffs for file paths or personal data before sharing.
