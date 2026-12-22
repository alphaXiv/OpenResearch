# OpenResearch USTC

<img src=".github/readme-assets/openresearch.svg" alt="OpenResearch" width="52" align="right" />

面向中国科学技术大学（USTC）共享 GPU 算力平台的 OpenResearch 定制版。它将科研智能体、代码管理、实验提交、训练监控和结果分析整合到一个本地 Dashboard 中，通过 SSH 和 Torque PBS 在学校集群上执行实验。

本仓库基于 [alphaXiv/OpenResearch](https://github.com/alphaXiv/OpenResearch) 修改，保留原项目的 MIT 许可证。建议使用 Windows + WSL2 Ubuntu 或 Linux 部署。

## 主要功能

- 支持 **Torque PBS**、学校的 `startdocker` 容器启动方式，以及按 GPU 型号汇总空闲数和总数。
- **实验管理**支持 GPU 型号、数量、时限和镜像选择，自动提交代码快照、获取作业编号、跟踪排队和运行状态并回传结果。没有空闲卡时仍可提交排队。
- **结构化监控**展示训练阶段、指标、进度和预计完成时间，优先由程序解析日志，减少模型调用和误报。
- **模型分工**让主模型负责科研设计和分析，可另外配置实验执行模型、运行看护模型和 Auto 审查模型。
- **研究分支**支持从已有对话和实验版本创建独立分支，继承摘要上下文，分别验证想法，再由主对话汇总。
- **用量统计**展示近 7 天已记录的 Token，以及 ChatGPT、Antigravity 等支持的账号额度。Antigravity 的后台文本任务采用精简上下文。

## 适配平台

| 环境 | 用途 | 支持情况 |
| --- | --- | --- |
| Windows 10/11 + WSL2 Ubuntu（x86_64） | 本地 Dashboard、项目代码、智能体、实验管理 | 本定制版的主要验证环境 |
| Linux（x86_64） | 本地或服务器上的 Dashboard | 适用相同的 Linux CLI 部署步骤，具体发行版需验证 |
| USTC GPU 算力平台（gwork / Torque PBS） | 训练、评估及结果保存 | 已适配学校的 GPU 资源编码与容器运行方式 |
| macOS、Windows 原生应用及其他计算后端 | 原版功能 | 保留相关源码，定制版未逐个平台验证 |

本地机器无需 GPU。训练所需的 GPU 由学校调度器分配。本定制版针对 USTC 的 Torque PBS 环境，其他 PBS 集群的资源语法和容器启动机制可能不同，需要适配。

```mermaid
flowchart LR
    U["Windows 浏览器"] --> D["WSL2 / Linux Dashboard"]
    D --> A["科研智能体与本地 Git 项目"]
    D -->|SSH 与代码快照| L["学校登录节点"]
    L -->|qsub / qstat| Q["Torque PBS 队列"]
    Q --> G["计算节点 · startdocker · GPU"]
    G --> S["共享存储 · 数据集 / 输出 / 日志"]
    S -->|状态与结果同步| D
```

## 快速上手

### 1. 本地安装

首先安装 WSL2 Ubuntu（Windows 用户），在 Ubuntu 终端执行以下操作。Linux 用户可直接在终端执行。建议在 WSL 的 Linux 文件系统（例如 `~/src`）中克隆项目。

安装前需要准备以下工具。

- Git、OpenSSH、Rustup（Rust 版本由 [rust-toolchain.toml](rust-toolchain.toml) 指定）。
- Node.js 24、pnpm 12.16.1（项目锁定版本）。
- Zig 0.17.1（`zig` 命令需在 PATH 中），用于编译兼容集群 Linux 节点的静态 `orx-host`。

```bash
sudo apt update
sudo apt install -y build-essential pkg-config libssl-dev libsqlite3-dev \
  curl git openssh-client tmux zenity

mkdir -p ~/src
cd ~/src
git clone -b codex/ustc-openresearch https://github.com/Wayne-Zeng357/OpenResearch-ustc.git
cd OpenResearch-ustc

rustup toolchain install
rustup target add x86_64-unknown-linux-musl
npm install -g pnpm@12.16.1
pnpm --dir ui install --frozen-lockfile
pnpm --dir ui build

cargo install --locked cargo-zigbuild --version 0.23.4
node scripts/build-host.mjs --target x86_64-unknown-linux-musl

ORX_EMBED_HOST_DIR="$PWD/target/host-binaries" \
  cargo build --release --locked --bin orx

mkdir -p ~/.local/bin
install -m 755 target/release/orx ~/.local/bin/orx
export PATH="$HOME/.local/bin:$PATH"
orx --version
```

这里需要事先安装 Rustup、Node.js 和 Zig（参见 [Rustup](https://rustup.rs/)、[Node.js](https://nodejs.org/) 和 [Zig](https://ziglang.org/download/)）。构建使用本仓库的源码，包含 PBS 定制；通过上游安装脚本下载的官方二进制不包含这些定制。

### 2. 启动 Dashboard

```bash
orx --no-telemetry up --no-browser --port 4791
```

在 Windows 或 Linux 浏览器中打开 [http://127.0.0.1:4791](http://127.0.0.1:4791)。初次使用时，按页面提示安装或登录至少一个智能体。如果希望退出终端后 Dashboard 仍继续运行，可在 `tmux` 会话内启动上述命令。

首次登录后，在**设置 → 外观**选择中文（若界面已经是中文可跳过）。WSL 用户应启用 WSLg 并安装 `zenity`，以使用图形化项目文件夹选择器。

Dashboard 默认只监听本机。该服务可以控制科研智能体和终端，请保留本地访问方式。

### 3. 配置学校集群

在 WSL 中配置 SSH（修改 `~/.ssh/config`）。使用学校提供的登录地址、端口及个人账号，参考以下配置。

```sshconfig
Host ustc-gpu
    HostName YOUR_CLUSTER_HOST
    Port YOUR_SSH_PORT
    User YOUR_ACCOUNT
    ServerAliveInterval 30
    ServerAliveCountMax 3
```

将占位符替换为实际值，并按学校允许的方式配置认证。先在终端确认 `ssh ustc-gpu` 能登录。登录节点只用于查看状态、传输文件和提交作业。

在 Dashboard 打开**设置 → 算力（Compute）→ Torque PBS**，按下表填写。

| 设置项 | 填写方式 |
| --- | --- |
| 登录节点 | SSH 别名，例如 `ustc-gpu` |
| 数据目录 | 学校分配给你的 GPU 集群私有共享存储目录，例如 `/gdata2/your_account` |
| 代码目录 | 学校允许挂载的个人代码目录，按平台实际路径填写 |
| 实验运行目录 | 数据目录下的独立子目录，例如 `/gdata2/your_account/orx-native` |
| GPU 型号和数量 | 推荐起步为 1 张 RTX 2080 Ti |
| 运行时限 | 建议填 `24:00:00`，按实验耗时和平台规则调整 |
| 容器镜像 | 学校平台上可用、与实验依赖匹配的镜像 |
| startdocker -u | 例如 `--ipc=host --shm-size 4G`，按数据加载需求调整 |

保存后点击 GPU 刷新按钮查看资源。请确认共享目录能够被登录节点和计算节点访问。学校的镜像、资源权限与计费以实际账号和平台规定为准。

当前支持选择 GTX 1080 Ti、RTX 2080 Ti、RTX 3080 Ti、RTX 3090、NVIDIA A40、Tesla V100，以及 K100ai DCU 资源。不同型号支持的卡数以界面为准，DCU 需要对应的运行环境。

也可以通过以下 CLI 命令检查配置和设置默认算力。

```bash
orx compute show pbs
orx compute test pbs
orx compute gpus --json
orx compute default set pbs --machine
```

### 4. 配置智能体与模型

在**设置 → 智能体（Agents）**中安装或登录 Codex、OpenCode、Claude Code 或 Google Antigravity 等。也可以在 OpenCode 中配置可用的自定义模型服务。

| 模型角色 | 负责工作 | 配置建议 |
| --- | --- | --- |
| 主对话模型 | 阅读论文、提出研究方案、设计实验、分析结果 | 选择能力较强的模型 |
| 实验执行模型 | 配置环境、准备实验、提交作业、修复常见问题和监控配置 | 选择擅长代码的低成本模型 |
| 运行看护模型 | 阅读短摘要，生成实验进展 | 选择低延迟、小模型 |
| Auto 审查模型 | 在 OpenCode 的 Auto 模式下审核拟执行的命令 | 选择可靠的轻量模型 |

模型连接测试可在相关设置项下完成。点击侧栏底部的用量面板查看额度。模型请求可能将相应上下文发送给所选服务提供方，按科研数据要求选择服务。

### 5. 导入项目并提交第一个实验

1. 在本地准备要复现的代码仓库，使用 Dashboard 的导入功能选择该文件夹。
2. 在学校的个人共享存储中准备数据集、预训练权重和所需 Python/Conda 环境。确认环境能在选择的容器镜像中访问。
3. 新建研究对话，在聊天框中告诉智能体实验目标、数据路径、环境及 GPU 需求。例如下面这条指令。

   > 请复现当前项目的 Breakfast 数据集 split 1 基线。数据位于 /gdata2/your_account/datasets/breakfast，使用容器可访问的已配置 Python 环境，申请 1 张 RTX 3090，运行时限 24 小时。检查数据与配置，使用 OpenResearch 的 PBS 后端提交并配置训练监控，完成后汇总指标和产物。

4. 智能体会准备实验节点及代码快照。依需求在实验面板点击**提交到 PBS**，可修改 GPU 型号、数量、运行时限和镜像。若智能体已经提交，则直接查看该次运行，避免重复提交。
5. 等待学校调度。进入计算节点后，OpenResearch 会持续跟踪日志、训练进度和指标；实验结束时，结果回到发起实验的对话。

也可以在实验已初始化后由 CLI 提交。`1:A` 是学校单张 RTX 3090 的资源编码。

```bash
orx exp run EXP_ID --backend pbs --flavor 1:A --timeout 1d
```

`EXP_ID` 由 OpenResearch 创建实验时分配。镜像未显式指定时使用已保存的 PBS 配置。

## 使用注意事项

- 显卡由 PBS 分配，训练代码和脚本不要自行覆盖 `CUDA_VISIBLE_DEVICES`；资源编码区分大小写。
- 训练作业在计算节点的 `startdocker` 容器中启动。尽量使用容器内可访问的绝对解释器路径，确保镜像、Python、PyTorch 及 CUDA 版本匹配。
- 项目代码由 OpenResearch 快照同步，数据集、模型权重等大文件应保存在集群共享存储中。
- 作业排队时间取决于资源和平台调度策略。Dashboard 暂时断开不会终止已提交的独立 PBS 作业。
- 连接失败或提交结果暂时未知时，先核对已记录的 PBS 作业编号与队列状态，避免重复申请资源。
- 如果已经分配 GPU 但容器尚未启动，可检查对应远端运行目录下的 `pbs.err`、`pbs.out` 和 `pbs.timeline`。程序日志可通过 `orx logs RUN_ID --summary` 查看。
- 更新定制版时使用本仓库的源码重新编译。建议等待研究对话结束，备份本地数据，再重启 Dashboard。
- Linux 默认将配置保存在 `~/.config/openresearch`，将聊天、实验记录及工作目录保存在 `~/.local/share/openresearch`。这些数据应留在个人电脑上，实际目录可以在设置中查看。

## 开发与维护

- [架构与实现说明](arc/)（实验、远程连接、本地存储、智能体等）
- [智能体使用指南](SKILL.md)
- [端到端测试说明](e2e/README.md)

原版源码、必要的内置示例、构建脚本和测试均保留，便于继续同步上游更新。本仓库采用 [MIT 许可证](LICENSE)，原项目和引用信息见 [CITATION.cff](CITATION.cff)。
