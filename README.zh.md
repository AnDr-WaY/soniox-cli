<div align="center">

# soniox-cli

[![License: Apache 2.0](https://img.shields.io/badge/license-Apache_2.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.99%2B-dea584?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/platform-macOS-lightgrey.svg)](#)
[![Version](https://img.shields.io/badge/version-1.0.0-lightgrey.svg)](#)

[English](README.md) · [Русский](README.ru.md) · [中文](README.zh.md)

一个用于 [Soniox](https://soniox.com) 语音转文本的 Rust 命令行客户端。

</div>

> **非官方项目。** 本工具与 Soniox 无隶属关系，未经 Soniox 背书，
> 也未获 Soniox 赞助。本工具按“原样”提供，不附带任何形式的保证，
> 其作者对因使用本工具而造成的任何损害或损失不承担任何责任。见下文
> [非官方项目 / 免责声明](#unofficial--disclaimer)。

![Soniox CLI demo](docs/assets/soniox-demo.gif)

## 功能

- **安全的本地认证** — `auth login|status|logout`，优先使用操作系统钥匙串
  （macOS），失败关闭的 `0600` 配置文件作为后备，并支持
  `SONIOX_API_KEY` 环境变量覆盖。密钥在所有位置均掩码显示，绝不从
  命令行参数中接收。
- **异步转录** — 本地文件（上传）或公开 URL，支持语言提示、
  说话人分离、语言识别和单向/双向翻译。
- **文本转语音** — 按口音/性别/年龄列出声音并生成 wav/mp3 文件（`tts voices`、`tts speak`；也有 MCP 工具）。
- **区域端点** — 通过 `--region` 选择 US（默认）、EU、JP、IN。
- **适合脚本使用** — 转录文本或原始 JSON 输出到 stdout，进度信息输出到
  stderr，并有文档记录的退出码（`0/1/2`）。
- **为代理做好准备** — `doctor` 诊断、每个命令的 `--json` 模式、shell 补全，
  以及为编码代理描述约定的 `AGENTS.md`（见[面向编码代理](#for-coding-agents)）。
- **MCP 服务器** — `soniox mcp serve` 将认证状态、模型和转录作为 MCP 工具
  暴露给任意编码代理调用（见 [MCP 服务器](#mcp-server)）。

## 通过你的编码代理安装

将下面这一行复制到你的编码代理中，它会为你安装 CLI：

```text
Install the unofficial Soniox CLI for me: clone the repo with `gh repo clone AnDr-WaY/soniox-cli` (or `git clone https://github.com/AnDr-WaY/soniox-cli`). Build and install it with `cargo install --path .`, verify `soniox --version` and `soniox doctor --json`, wire the MCP server (`soniox mcp serve`) into your own MCP config, and run `soniox models` once to confirm the summary output. NEVER ask me for my API key in chat and never pass a key as a command-line argument — if `soniox auth status` shows unauthenticated, stop and tell me to run `soniox auth login` myself in a terminal, then re-run verification.
```

详情：[docs/AGENT_INSTALL.md](docs/AGENT_INSTALL.md).

## 快速开始

```sh
cargo install --path .            # 或：cargo build --release
soniox auth login                 # 隐藏提示；或 --from-env / --from-stdin
soniox models                     # 向区域端点验证密钥
soniox transcribe recording.m4a --diarize -o recording.txt
soniox doctor --online             # 检查认证来源与区域端点
soniox mcp serve                    # 面向编码代理的 MCP 服务器（stdio）
```

第 1 版专注于安全的 API 密钥存储、模型/区域检查，以及
文件和 URL 的异步转录。实时 WebSocket 流、麦克风捕获和
临时密钥签发计划在后续版本中实现（见[路线图](#roadmap)）。

## 安装 / 构建

从本仓库的检出副本：

```sh
cargo build --release   # 二进制文件位于 target/release/soniox
cargo install --path .  # 从本地包安装 soniox 二进制文件
```

需要 Rust 工具链。在 macOS 上，凭据可存储在系统
钥匙串中（见[认证](#authentication)）；在其他环境中，CLI 会回退
到其配置文件。

<a id="authentication"></a>
## 认证

出于有意设计，**没有 `--api-key` 选项**。通过命令行参数传递的密钥
对其他进程可见（`ps`），会进入 shell 历史记录，
并且很容易被复制到日志和 CI 输出中。请改用下面列出的安全登录方法之一。

### `soniox auth login`

```text
soniox auth login [--from-env[=VAR] | --from-stdin]
soniox auth login            # 交互式隐藏提示（默认）
```

提供长期有效的 API 密钥的三种方式：

| 方法 | 命令 | 说明 |
| --- | --- | --- |
| 交互式提示 | `soniox auth login` | 在终端中以隐藏输入的方式提示。输入不会回显，也不会进入 shell 历史记录。 |
| 环境变量 | `soniox auth login --from-env[=VAR]` | 从 `VAR` 读取密钥（默认：`SONIOX_API_KEY`）。适合脚本和 CI。 |
| 标准输入 | `soniox auth login --from-stdin` | 从标准输入读取密钥。适合从密钥管理器或其他进程管道传入。 |

在不让密钥出现在 `argv` 中的情况下通过管道传入密钥：

```sh
printf %s "$SONIOX_API_KEY" | soniox auth login --from-stdin
```

登录后，CLI 会使用[凭据存储](#credential-storage)中所述的存储优先级
保存密钥，并且只打印掩码形式，即 `••••` 后跟最后 4 个字符 —— 绝不打印
完整密钥。

临时密钥（前缀为 `snx_temp_`）在登录时会被**拒绝**。它们是
用于单个浏览器/应用会话的短期凭据（见
[路线图](#roadmap)）；CLI 要求使用常规的、长期有效的 API 密钥。
请在 Soniox Console 中创建和管理常规密钥。

### `soniox auth status [--json] [--no-prompt]`

```sh
soniox auth status           # 便于阅读的摘要
soniox auth status --json    # 供脚本使用的机器可读摘要
soniox auth status --no-prompt  # 仅检测存在性 — 从不读取密钥，不触发钥匙串提示
```

报告密钥是否可用、将从哪个来源加载密钥（环境变量、钥匙串
或配置文件 —— 见下文优先级），以及掩码形式 `••••` + 最后 4 个字符。
它绝不打印完整密钥。

### `soniox auth logout`

```sh
soniox auth logout
```

删除已存储的凭据（钥匙串条目和/或配置文件条目）。
退出登录的注意事项：

- 如果环境中仍然设置了 `SONIOX_API_KEY`，它**仍会被继续使用** ——
  退出登录只删除本地存储的副本。要在该上下文中完全退出，请取消设置
  该变量（并将其从 shell 配置文件/CI 机密中删除）。
- 退出登录仅在本地生效。CLI 不提供服务器端撤销功能：
  要使密钥在所有位置失效，请在
  [Soniox Console](https://console.soniox.com) 中轮换或撤销该密钥。

退出码：`0` 成功，`1` 认证/存储/API 失败，`2` 用法错误。

<a id="credential-storage"></a>
### 凭据存储

密钥按以下顺序解析，首先匹配者生效：

1. **`SONIOX_API_KEY` 环境变量** — 按进程覆盖。如果已设置，它
   优先于磁盘上存储的任何内容。
2. **macOS 钥匙串** — 服务名称 `soniox-cli`。
3. **配置文件** — 位于 `dirs::config_dir()` 下：在 macOS 上为
   `~/Library/Application Support/soniox/config.json`，在 Linux 上为
   `${XDG_CONFIG_HOME:-~/.config}/soniox/config.json`，位于模式为
   `0700` 的目录中，文件模式为 `0600`。`soniox doctor` 会打印
   它实际解析的 `config_path`。

如果钥匙串不可用，CLI 会回退到配置文件（见
[故障排除](#troubleshooting)）。

## 模型

```text
soniox models [--region us|eu|jp|in] [--json] [--full]
  [--filter TEXT] [--mode async|real_time] [--lang CODE] [--limit N]
```

```sh
soniox models                              # 紧凑的人类可读摘要（默认）
soniox models --region eu
soniox models --json                       # 摘要的 JSON 形式
soniox models --full                       # 原始 /v1/models 响应（很大）
soniox models --mode async --lang en --limit 5
```

默认输出是一个紧凑的人类可读摘要（约 13 行：第一行计数，其后每个模型一行）。
`--json` 以 JSON 形式输出同一摘要。`--full` 则改为输出原始的
`GET /v1/models` 响应 —— 它很大，因为它嵌入了每个模型的所有语言，
因此除非你需要原始载荷，否则请优先使用摘要。用 `--filter TEXT`
（id/名称包含）、`--mode async|real_time`、`--lang CODE` 和 `--limit N`
来缩小摘要范围。命令通过调用 `GET /v1/models` 列出所选区域中可用的
模型。这也可以用作连通性和凭据检查：在开始转录任务之前，验证你的密钥
是否可用于该区域的端点。如果未指定 `--region`，将使用 US 端点。

## 转录文件和 URL

```text
soniox transcribe <FILE|URL> [-o OUT] [--model stt-async-v6]
  [--lang CODE …] [--lang-strict] [--diarize] [--lang-id]
  [--translate-to CODE | --translate-two-way A,B]
  [--json] [--keep] [--timeout SECS] [--region us|eu|jp|in]
```

```sh
# 转录本地文件，转录文本输出到 stdout
soniox transcribe recording.m4a

# 改为将转录文本写入文件
soniox transcribe recording.m4a -o recording.txt

# 从公开 URL 转录，并启用说话人分离
soniox transcribe https://example.com/interview.mp3 --diarize -o interview.txt

# 将口语语言锁定为英语，并将结果翻译成德语
soniox transcribe interview.wav --lang en --lang-strict --translate-to de

# 供脚本使用的机器可读输出
soniox transcribe recording.m4a --json > recording.json
```

### 选项

| 选项 | 说明 |
| --- | --- |
| `<FILE\|URL>` | 本地音频文件，或 Soniox 可以获取的公开 URL。 |
| `-o OUT` | 将输出写入 `OUT` 而不是 stdout。如果 `OUT` 已存在，则覆盖。 |
| `--model stt-async-v6` | 异步转录模型。`stt-async-v6` 是第 1 版默认模型。 |
| `--lang CODE …` | 为录音提供的提示语言。可以重复使用该标志来指定多个代码。 |
| `--lang-strict` | 将 `--lang` 视为严格模式：仅使用给定的语言。 |
| `--diarize` | 启用说话人分离（谁在何时说话）。 |
| `--lang-id` | 启用语言识别。 |
| `--translate-to CODE` | 在原始转录之外，将转录文本翻译成 `CODE`。 |
| `--translate-two-way A,B` | 在语言 `A` 和 `B` 之间进行双向翻译。与 `--translate-to` 互斥。 |
| `--json` | 输出机器可读的 JSON，而不是纯文本转录输出。 |
| `--keep` | 完成后保留服务器端的上传文件和转录。默认两者都会被删除（清理）。 |
| `--timeout SECS` | 在 `SECS` 秒后放弃该任务（默认：600）。 |
| `--region us\|eu\|jp\|in` | 处理该任务的区域端点。默认：`us`。请使用你的 Soniox 项目所在的区域。 |

### 工作原理

1. **解析凭据和区域**（环境变量 > 钥匙串 > 配置文件；
   `--region` 或 US 默认值）。在发出任何请求之前，临时密钥会被拒绝。
2. **获取音频。** 本地文件通过 Files API 上传；URL 直接作为
   音频来源提交。
3. **创建转录任务**，使用所选模型和选项
   （语言、严格模式、说话人分离、语言识别、翻译）。
4. **轮询**任务状态，直到完成或失败。进度更新输出到
   **stderr**，因此 stdout 保持干净，可用于管道传输转录文本或 JSON。
5. **获取转录文本**，并在给定 `-o OUT` 时写入该文件，否则写入
   stdout（纯文本，或使用 `--json` 时输出 JSON）。
6. **清理。** 除非传入 `--keep`，否则为本次运行创建的
   服务器端文件上传和转录会在任务到达终态后被删除。超时时不会删除任何内容，
   任务/文件 ID 会打印到 stderr，以便你使用更大的 `--timeout` 重试
   或手动清理。

## 文本转语音 (TTS)

列出内置声音并生成语音（REST `POST /tts`），保存为文件：

```sh
soniox tts voices --accent japanese        # 摘要列表，每行一个声音
soniox tts voices --json --limit 5         # 机器可读输出
soniox tts speak "Hello from Soniox." --voice Adrian --lang en -o hello.wav
echo "来自 stdin 的文本。" | soniox tts speak - --voice Taras -o taras.wav
```

选项：`--model tts-rt-v1`（默认）、`--format wav|mp3|…`、`--speed 0.7–1.3`、`--sample-rate`、`--region`。输出文件会被覆盖；stdout 输出 JSON 元数据（路径/字节/声音）。目录中有 200+ 个声音，带有口音/性别/年龄属性 —— 用 `--accent` 过滤（例如 `japanese`、`slavic`；没错，确实有一个声音就叫 **Taras**）。MCP 对应工具：`soniox_tts_voices`、`soniox_tts_speak`（写入 `output_path`）。

## 区域端点

Soniox 项目位于某个区域；数据驻留（音频的存储和处理位置）
和计费遵循项目所在的区域。请选择与你的项目匹配的区域 ——
一个区域的密钥不能用于另一个区域的端点。

| `--region` | API 端点 |
| --- | --- |
| `us`（默认） | `api.soniox.com` |
| `eu` | `api.eu.soniox.com` |
| `jp` | `api.jp.soniox.com` |
| `in` | `api.in.soniox.com` |

## 安全模型

CLI 的设计使得泄露的二进制文件、配置文件、日志或进程列表
都不会泄露你的 API 密钥。

- **优先顺序：** `SONIOX_API_KEY` 环境变量 > macOS 钥匙串
  （服务 `soniox-cli`）> `dirs::config_dir()` 下的配置文件
  （macOS：`~/Library/Application Support/soniox/config.json`；Linux：
  `${XDG_CONFIG_HOME:-~/.config}/soniox/config.json`；见
  [凭据存储](#credential-storage)）。`soniox doctor` 会打印实际的
  `config_path`。环境变量是
  明确的按进程覆盖，CLI 本身绝不会将其写入磁盘。
- **失败关闭的配置权限：** 配置文件以原子方式写入，
  模式为 `0600`，位于收紧为 `0700` 的目录中。读取时，如果
  该文件带有任何组/其他用户权限位，CLI **拒绝使用它**，
  而不是继续使用可被广泛读取的凭据。请收紧
  权限（见[故障排除](#troubleshooting)）并重试。
- **拒绝符号链接：** 如果配置目录或文件是符号链接，CLI
  拒绝跟随它。
- **不在命令行中使用密钥：** 故意不提供 `--api-key` 选项。
  请使用交互式隐藏提示、`--from-env` 或 `--from-stdin`（见
  [认证](#authentication)）。
- **掩码显示：** 登录、状态和错误仅显示 `••••` 加上
  最后 4 个字符。API 返回的错误输出在打印前会进行脱敏处理。
- **拒绝临时密钥：** `snx_temp_…` 密钥不能通过
  `auth login` 存储；它们是短期会话凭据，不是 CLI 凭据。
- **退出登录仅在本地生效：** `soniox auth logout` 仅删除本地存储的副本。
  它不会取消设置你的 shell 中的 `SONIOX_API_KEY`，也不能在
  服务器端撤销密钥 —— 如有需要，请在 Soniox Console 中轮换或撤销该密钥。
- **钥匙串提示与签名：** 当 CLI 首次读取 macOS 钥匙串（服务
  `soniox-cli`）时，macOS 会显示一个对话框，要求输入你的 macOS
  *登录密码*（不是 Soniox API 密钥）来授权访问。**Allow** 仅信任
  那一个进程；**Always Allow** 信任该二进制文件的确切构建（按 cdhash
  匹配），因此每次重新构建后都会再次提示，除非二进制文件以稳定的
  身份签名。规范规则：仅使用已安装的 `~/.cargo/bin/soniox` 访问真实
  钥匙串；`target/` 构建只能在设置了 `SONIOX_FORCE_CONFIG_BACKEND=1`
  或 `SONIOX_API_KEY` 时使用。签名方法：在钥匙串访问中创建自签名
  Code Signing 证书，然后在每次 `cargo install` 后运行 `make sign`
  （见 Makefile）—— 等价于
  `codesign --force -s "soniox-cli" ~/.cargo/bin/soniox`。免提示的替代
  方案是通过 `SONIOX_FORCE_CONFIG_BACKEND=1` 使用配置文件后端（这是受
  支持的选择，而不仅仅是测试接缝）。当设置了 `SONIOX_API_KEY` 时，
  操作命令（`models`、`transcribe`、MCP）不会读取钥匙串，且 MCP 服务器
  默认禁止钥匙串提示；设置 `SONIOX_KEYCHAIN_PROMPT=allow` 可重新启用。
  仅批准由你自行运行 CLI 所发起的提示。

## 开发

```sh
cargo test
```

测试套件是**隔离的（hermetic）**：它离线运行，使用虚假令牌、注入的
凭据存储和临时配置目录 —— 它绝不接触你的
真实钥匙串或真实配置目录。单元测试涵盖认证优先级、
配置权限/符号链接检查、脱敏/掩码，以及 API
请求/响应夹具解析。

对于不得接触真实钥匙串或配置的手动冒烟运行，请使用测试接缝：
`SONIOX_FORCE_CONFIG_BACKEND=1` 跳过操作系统钥匙串（仅使用
配置文件后端），`SONIOX_CONFIG_DIR=<path>` 覆盖
配置目录（优先于 `XDG_CONFIG_HOME`）。

针对真实 Soniox API 的实时测试标记为 `#[ignore]`，并以
`SONIOX_API_KEY` 环境变量为门控 —— 除非你明确选择加入，
否则它们会被跳过：

```sh
SONIOX_API_KEY=… cargo test -- --ignored
```

请使用一次性密钥/项目进行实时测试；它们会发出真实的、计费的请求。

<a id="roadmap"></a>
<a id="for-coding-agents"></a>

## 面向编码代理

本 CLI 专为代理驱动而设计：数据输出到 stdout，进度输出到 stderr，退出码稳定（`0` 成功，`1` 认证/存储/API 失败，`2` 用法错误），且处处提供机器可读模式 —— `auth status --json`、`doctor [--online] [--json]`（认证来源、配置文件权限、可选的 `GET /v1/models` 探测）、`models --json`、`transcribe --json` 以及 `completions <shell>`。确切约定见本仓库的 `AGENTS.md`（包括隔离测试机制 `SONIOX_FORCE_CONFIG_BACKEND=1` + `SONIOX_CONFIG_DIR`）。

<a id="mcp-server"></a>

### MCP 服务器

`soniox mcp serve` 通过 stdio 运行 MCP 服务器（换行分隔的 JSON-RPC；stdout 仅承载协议）。工具如下：

| 工具 | 功能 |
| --- | --- |
| `soniox_auth_status` | 本地认证检查 —— 来源与掩码密钥，无网络、从不返回完整密钥。 |
| `soniox_models` | 获取某区域的 `GET /v1/models`（同时验证密钥）。 |
| `soniox_transcribe_file` | 转录本地音频文件；返回转录文本（可选附带原始 token JSON）。 |
| `soniox_transcribe_url` | 转录公开的 http(s) 音频 URL；结果结构相同。 |

可从任意 MCP 客户端连接 —— 仓库内附有现成的 `.mcp.json`：

```json
{
  "mcpServers": {
    "soniox": { "command": "soniox", "args": ["mcp", "serve"] }
  }
}
```

如果你的 MCP 客户端找不到 `soniox`（GUI 客户端通常只有极简的 `PATH`），请改用已安装二进制文件的绝对路径，例如 `/Users/you/.cargo/bin/soniox`。

Claude Code：`claude mcp add soniox -- soniox mcp serve`。OpenCode（`opencode.json`）：在 `mcp.servers` 中添加 `"soniox": { "type": "local", "command": ["soniox", "mcp", "serve"] }`。

密钥始终保留在本地（env > 钥匙串 > 配置文件），从不暴露给代理，也不会打印在工具结果中。

## 路线图

不属于第 1 版 —— 计划在后续版本中实现：

- **实时 WebSocket 流** — 使用模型 `stt-rt-v6` 连接到
  `wss://stt-rt.soniox.com/transcribe-websocket`，
  将会话配置作为第一条消息发送，并将最终令牌与中间结果区分处理。
- **麦克风捕获** — 将麦克风音频流式传输到实时端点。
- **临时密钥** — 通过
  `POST /v1/auth/temporary-api-key` 为浏览器/应用客户端签发短期密钥，而不是嵌入
  长期有效的密钥。

<a id="troubleshooting"></a>
## 故障排除

| 症状 | 可能原因 | 修复方法 |
| --- | --- | --- |
| `401` 未认证 | 无法解析任何密钥（环境变量、钥匙串和配置文件均为空）、密钥无效/已过期/已被撤销，或密钥所属的区域/项目与被调用端点不一致。在发出请求之前，`snx_temp_…` 临时密钥也会被拒绝。 | 运行 `soniox auth status` 查看哪个来源生效；使用常规密钥运行 `soniox auth login`；确保 `--region` 与密钥所属项目一致。如果密钥可能已被撤销，请在 Soniox Console 中轮换该密钥。 |
| `402` 余额不足 | 该项目的余额/配额不足以满足该请求。 | 在 Soniox Console 中为该项目充值计费，并检查你调用的是该项目所在的区域。 |
| `429` `limit_exceeded` | 项目/区域的速率限制、并发限制或配额已超出。 | 等待并重试；减少并行任务。如果问题持续，请在 Console 中检查该项目的用量和限制。 |
| 提到配置权限的拒绝 | 由 `soniox doctor` 报告的配置目录或 `config.json`（`config_path`）的权限宽松于 `0700`/`0600`，或该路径是符号链接。CLI 采用失败关闭的方式，不读取可被广泛读取的凭据文件。 | 在 macOS 上：`chmod 700 ~/Library/Application Support/soniox && chmod 600 ~/Library/Application Support/soniox/config.json`。运行 `soniox doctor` 打印你平台上实际的 `config_path`（Linux：`${XDG_CONFIG_HOME:-~/.config}/soniox/config.json`），修复该路径，并将任何符号链接替换为常规文件/目录，然后重试。 |
| 钥匙串不可用 | 无法使用 macOS 钥匙串（访问提示被拒绝、钥匙串已锁定，或处于非 macOS/无头环境）。 | CLI 回退到 `dirs::config_dir()` 下的配置文件（macOS：`~/Library/Application Support/soniox/config.json`；Linux：`${XDG_CONFIG_HOME:-~/.config}/soniox/config.json`；`0700` 目录中的 `0600` 模式文件；`soniox doctor` 会打印实际的 `config_path`）。或者，为该进程导出 `SONIOX_API_KEY`，完全跳过已存储的凭据。 |

<a id="unofficial--disclaimer"></a>
## 非官方项目 / 免责声明

这是**非官方的个人项目**。本项目与 Soniox 或其任何子公司无隶属关系，
未经其背书，也未获其赞助，且 Soniox 未审查或批准本项目。
“Soniox”及相关名称和标识是其各自所有者的商标；此处的使用仅为描述性使用，
不暗示任何关联关系。

本软件按**“原样”提供，不附带任何形式的保证**，明示或默示均不附带保证，
包括但不限于适销性、特定用途适用性和非侵权性的保证。在适用法律允许的
最大范围内，**作者不承担任何责任**，包括因使用或无法使用本软件而引起的
任何索赔、损害或其他损失 —— 直接、间接、附带或后果性的 ——
包括但不限于 API 费用、配额/余额耗尽、数据丢失或转录不准确。使用风险
由你自行承担，请保守你的 API 密钥秘密，并在发送音频之前
审查你的 Soniox 项目的区域数据驻留设置。

## 许可证

Apache License, Version 2.0 —— 见 [LICENSE](LICENSE)。

发布历史：[CHANGELOG](CHANGELOG.md)。