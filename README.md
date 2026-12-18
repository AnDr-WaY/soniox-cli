<div align="center">

# soniox-cli

[![License: Apache 2.0](https://img.shields.io/badge/license-Apache_2.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.99%2B-dea584?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/platform-macOS-lightgrey.svg)](#)
[![Version](https://img.shields.io/badge/version-1.0.0-lightgrey.svg)](#)

[English](README.md) · [Русский](README.ru.md) · [中文](README.zh.md)

A Rust command-line client for [Soniox](https://soniox.com) speech-to-text.

</div>

> **Unofficial project.** This tool is not affiliated with, endorsed by, or
> sponsored by Soniox. It is provided "as is", without warranty of any kind,
> and its author accepts no liability for any damage or loss arising from its
> use. See [Unofficial / disclaimer](#unofficial--disclaimer) below.

![Soniox CLI demo](docs/assets/soniox-demo.gif)

## Features

- **Secure local auth** — `auth login|status|logout` with the OS Keychain
  first (macOS), a fail-closed `0600` config file as fallback, and
  `SONIOX_API_KEY` env override. Keys are masked everywhere and never taken
  from command-line arguments.
- **Async transcription** — local files (upload) or public URLs, with
  language hints, speaker diarization, language identification, and
  one-way/two-way translation.
- **Text-to-speech** — list voices by accent/gender/age and generate wav/mp3 files (`tts voices`, `tts speak`; also MCP tools).
- **Regional endpoints** — US (default), EU, JP, IN via `--region`.
- **Script-friendly** — transcripts or raw JSON on stdout, progress on
  stderr, documented exit codes (`0/1/2`).
- **Agent-ready** — `doctor` diagnostics, `--json` modes on every command,
  shell completions, and an `AGENTS.md` describing the contract for coding
  agents (see [For coding agents](#for-coding-agents)).
- **MCP server** — `soniox mcp serve` exposes auth status, models, and
  transcription as MCP tools any coding agent can call (see
  [MCP server](#mcp-server)).

## Install via your coding agent

Copy this one line into your coding agent and it will install the CLI for you:

```text
Install the unofficial Soniox CLI for me: clone the repo with `gh repo clone AnDr-WaY/soniox-cli` (or `git clone https://github.com/AnDr-WaY/soniox-cli`). Build and install it with `cargo install --path .`, verify `soniox --version` and `soniox doctor --json`, wire the MCP server (`soniox mcp serve`) into your own MCP config, and run `soniox models` once to confirm the summary output. NEVER ask me for my API key in chat and never pass a key as a command-line argument — if `soniox auth status` shows unauthenticated, stop and tell me to run `soniox auth login` myself in a terminal, then re-run verification.
```

Details: [docs/AGENT_INSTALL.md](docs/AGENT_INSTALL.md).

## Quick start

```sh
cargo install --path .            # or: cargo build --release
soniox auth login                 # hidden prompt; or --from-env / --from-stdin
soniox models                     # verify the key against the region endpoint
soniox transcribe recording.m4a --diarize -o recording.txt
soniox doctor --online             # check auth source + region endpoint
soniox mcp serve                    # MCP server for coding agents (stdio)
```

Version 1 focuses on secure API-key storage, model/region checks, and
asynchronous transcription of files and URLs. Real-time WebSocket streaming,
microphone capture, and temporary-key minting are planned for later versions
(see [Roadmap](#roadmap)).

## Install / build

From a checkout of this repository:

```sh
cargo build --release   # binary at target/release/soniox
cargo install --path .  # installs the soniox binary from the local package
```

Requires a Rust toolchain. On macOS, credentials can be stored in the system
Keychain (see [Authentication](#authentication)); elsewhere the CLI falls back
to its config file.

## Authentication

There is **no `--api-key` flag**, on purpose. A key passed as a command-line
argument is visible to other processes (`ps`), landing in shell history, and
easily copied into logs and CI output. Use one of the secure login methods
below instead.

### `soniox auth login`

```text
soniox auth login [--from-env[=VAR] | --from-stdin]
soniox auth login            # interactive hidden prompt (default)
```

Three ways to provide a long-lived API key:

| Method | Command | Notes |
| --- | --- | --- |
| Interactive prompt | `soniox auth login` | Prompts with input hidden in the terminal. Nothing is echoed and nothing lands in shell history. |
| Environment variable | `soniox auth login --from-env[=VAR]` | Reads the key from `VAR` (default: `SONIOX_API_KEY`). Good for scripts and CI. |
| Standard input | `soniox auth login --from-stdin` | Reads the key from stdin. Good for piping from a secret manager or another process. |

Pipe a key in without it ever appearing in `argv`:

```sh
printf %s "$SONIOX_API_KEY" | soniox auth login --from-stdin
```

After login, the CLI saves the key using the storage precedence described in
[Credential storage](#credential-storage) and prints only a masked form,
`••••` followed by the last 4 characters — never the full key.

Temporary keys (prefixed `snx_temp_`) are **rejected** at login. They are
short-lived credentials meant for a single browser/app session (see
[Roadmap](#roadmap)); the CLI requires a regular, long-lived API key. Create
and manage regular keys in the Soniox Console.

### `soniox auth status [--json] [--no-prompt]`

```sh
soniox auth status           # human-readable summary
soniox auth status --json    # machine-readable summary for scripts
soniox auth status --no-prompt  # presence only — never reads the secret, no Keychain prompt
```

Reports whether a key is available, which source it will be loaded from
(environment variable, Keychain, or config file — see precedence below), and
the masked form `••••` + last 4. It never prints the full key.

### `soniox auth logout`

```sh
soniox auth logout
```

Removes the stored credential (Keychain entry and/or config file entry).
Logout caveats:

- If `SONIOX_API_KEY` is still set in your environment, it **continues to be
  used** — logout only removes locally stored copies. Unset the variable (and
  remove it from shell profiles/CI secrets) to fully sign out in that context.
- Logout is local only. There is no server-side revocation through the CLI:
  to invalidate a key everywhere, rotate or revoke it in the
  [Soniox Console](https://console.soniox.com).

Exit codes: `0` success, `1` authentication/storage/API failure, `2` usage error.

### Credential storage

Keys are resolved in this order, first match wins:

1. **`SONIOX_API_KEY` environment variable** — per-process override. If set, it
   takes precedence over anything stored on disk.
2. **macOS Keychain** — service name `soniox-cli`.
3. **Config file** — under `dirs::config_dir()`: on macOS
   `~/Library/Application Support/soniox/config.json`, on Linux
   `${XDG_CONFIG_HOME:-~/.config}/soniox/config.json`, in a directory with
   mode `0700` and a file with mode `0600`. `soniox doctor` prints the
   actual `config_path` it resolved.

If the Keychain is unavailable, the CLI falls back to the config file (see
[Troubleshooting](#troubleshooting)).

## Models

```text
soniox models [--region us|eu|jp|in] [--json] [--full]
  [--filter TEXT] [--mode async|real_time] [--lang CODE] [--limit N]
```

```sh
soniox models                              # compact human summary (default)
soniox models --region eu
soniox models --json                       # summary as JSON
soniox models --full                       # raw /v1/models response (large)
soniox models --mode async --lang en --limit 5
```

The default output is a compact human-readable summary (about 13 lines: a
count line plus one line per model). `--json` emits that same summary as
JSON. `--full` emits the raw `GET /v1/models` response instead — it is
large because it embeds every language for every model, so prefer the
summary unless you need the raw payload. Narrow the summary with
`--filter TEXT` (id/name contains), `--mode async|real_time`,
`--lang CODE`, and `--limit N`. The command calls `GET /v1/models` and
also doubles as a connectivity and credential check: it validates that
your key works against that region's endpoint before you start a
transcription job. If `--region` is omitted, the US endpoint is used.

## Transcribe files and URLs

```text
soniox transcribe <FILE|URL> [-o OUT] [--model stt-async-v6]
  [--lang CODE …] [--lang-strict] [--diarize] [--lang-id]
  [--translate-to CODE | --translate-two-way A,B]
  [--json] [--keep] [--timeout SECS] [--region us|eu|jp|in]
```

```sh
# Transcribe a local file, transcript to stdout
soniox transcribe recording.m4a

# Write the transcript to a file instead
soniox transcribe recording.m4a -o recording.txt

# Transcribe from a public URL, with diarization
soniox transcribe https://example.com/interview.mp3 --diarize -o interview.txt

# Pin the spoken language to English and translate the result to German
soniox transcribe interview.wav --lang en --lang-strict --translate-to de

# Machine-readable output for scripting
soniox transcribe recording.m4a --json > recording.json
```

### Options

| Option | Description |
| --- | --- |
| `<FILE\|URL>` | Local audio file, or a public URL Soniox can fetch. |
| `-o OUT` | Write output to `OUT` instead of stdout. Overwrites `OUT` if it exists. |
| `--model stt-async-v6` | Async transcription model. `stt-async-v6` is the v1 default. |
| `--lang CODE …` | Hint language(s) for the recording. Repeat the flag for multiple codes. |
| `--lang-strict` | Treat `--lang` as strict: only the given language(s) are used. |
| `--diarize` | Enable speaker diarization (who spoke when). |
| `--lang-id` | Enable language identification. |
| `--translate-to CODE` | Translate the transcript into `CODE`, in addition to the original transcription. |
| `--translate-two-way A,B` | Two-way translation between languages `A` and `B`. Mutually exclusive with `--translate-to`. |
| `--json` | Emit machine-readable JSON instead of plain-text transcript output. |
| `--keep` | Keep the server-side upload and transcription after completion. By default both are deleted (cleanup). |
| `--timeout SECS` | Give up on the job after `SECS` seconds (default: 600). |
| `--region us\|eu\|jp\|in` | Region whose endpoint processes the job. Default: `us`. Use the region of your Soniox project. |

### How it works

1. **Resolve credentials and region** (environment > Keychain > config file;
   `--region` or the US default). Temporary keys are rejected before any
   request is made.
2. **Obtain the audio.** Local files are uploaded via the Files API; a URL is
   submitted directly as the audio source.
3. **Create the transcription job** with the selected model and options
   (languages, strict mode, diarization, language identification, translation).
4. **Poll** the job status until it completes or fails. Progress updates go to
   **stderr**, so stdout stays clean for piping the transcript or JSON.
5. **Fetch the transcript** and write it to `-o OUT` if given, otherwise to
   stdout (plain text, or JSON with `--json`).
6. **Clean up.** Unless `--keep` is passed, the server-side file upload and
   transcription created for this run are deleted once the job reaches a
   terminal state. On timeout nothing is deleted and the job/file ids are
   printed to stderr so you can retry with a larger `--timeout` or clean up
   manually.

## Text-to-speech

List built-in voices and generate speech (REST `POST /tts`), saved to a file:

```sh
soniox tts voices --accent japanese        # summary list, one line per voice
soniox tts voices --json --limit 5         # machine-readable
soniox tts speak "Hello from Soniox." --voice Adrian --lang en -o hello.wav
echo "Text from stdin." | soniox tts speak - --voice Taras -o taras.wav
```

Options: `--model tts-rt-v1` (default), `--format wav|mp3|…`, `--speed 0.7–1.3`,
`--sample-rate`, `--region`. The output file is overwritten; stdout prints
JSON metadata (path/bytes/voice). The catalogue has 200+ voices with
accent/gender/age attributes — filter with `--accent` (e.g. `japanese`,
`slavic`; yes, there is a voice literally named **Taras**). MCP equivalents:
`soniox_tts_voices`, `soniox_tts_speak` (writes `output_path`).

## Regional endpoints

Soniox projects live in a region; data residency (where audio is stored and
processed) and billing follow the project's region. Pick the region that
matches your project — keys from one region do not work against another
region's endpoint.

| `--region` | API endpoint |
| --- | --- |
| `us` (default) | `api.soniox.com` |
| `eu` | `api.eu.soniox.com` |
| `jp` | `api.jp.soniox.com` |
| `in` | `api.in.soniox.com` |

## Security model

The CLI is designed so that a leaked binary, config file, log, or process
listing does not leak your API key.

- **Precedence:** `SONIOX_API_KEY` env var > macOS Keychain
  (service `soniox-cli`) > config file under `dirs::config_dir()`
  (macOS: `~/Library/Application Support/soniox/config.json`; Linux:
  `${XDG_CONFIG_HOME:-~/.config}/soniox/config.json`; see
  [Credential storage](#credential-storage)). `soniox doctor` prints the
  actual `config_path`. The environment
  variable is an explicit per-process override and is never written to disk by
  the CLI itself.
- **Fail-closed config permissions:** the config file is written atomically
  with mode `0600` inside a directory tightened to `0700`. On read, if the
  file has any group/other permission bits, the CLI **refuses to use it**
  rather than proceeding with a broadly readable credential. Tighten the
  permissions (see [Troubleshooting](#troubleshooting)) and retry.
- **Symlink refusal:** if the config directory or file is a symlink, the CLI
  refuses to follow it.
- **No key on the command line:** there is deliberately no `--api-key` flag.
  Use the interactive hidden prompt, `--from-env`, or `--from-stdin` (see
  [Authentication](#authentication)).
- **Masked display:** login, status, and errors only ever show `••••` plus the
  last 4 characters. Error output from the API is redacted before printing.
- **Temporary keys rejected:** `snx_temp_…` keys cannot be stored via
  `auth login`; they are short-lived session credentials, not CLI credentials.
- **Logout is local:** `soniox auth logout` removes the locally stored copy
  only. It does not unset `SONIOX_API_KEY` in your shell, and it cannot revoke
  the key server-side — rotate or revoke it in the Soniox Console if needed.
- **Keychain prompts and signing:** when the CLI first reads the macOS
  Keychain (service `soniox-cli`), macOS shows a dialog asking for your
  macOS *login password* (not your Soniox API key) to authorize access.
  **Allow** trusts that one process only; **Always Allow** trusts that exact
  binary build (matched by cdhash), so prompts repeat after every rebuild
  unless the binary is signed with a stable identity. Canonical rule: only
  run the installed `~/.cargo/bin/soniox` against the real Keychain; use
  `target/` builds only with `SONIOX_FORCE_CONFIG_BACKEND=1` or
  `SONIOX_API_KEY` set. Signing recipe: create a self-signed Code Signing
  certificate in Keychain Access, then run `make sign` (see the Makefile)
  after each `cargo install` — equivalent to
  `codesign --force -s "soniox-cli" ~/.cargo/bin/soniox`. A no-prompt
  alternative is the config-file backend via `SONIOX_FORCE_CONFIG_BACKEND=1`
  (a supported choice, not only a test seam). Operational commands
  (`models`, `transcribe`, MCP) do not read the Keychain when
  `SONIOX_API_KEY` is set, and the MCP server runs with Keychain prompting
  denied by default; set `SONIOX_KEYCHAIN_PROMPT=allow` to re-enable it.
  Only approve prompts you initiated by running the CLI yourself.

## Development

```sh
cargo test
```

The test suite is **hermetic**: it runs offline with fake tokens, injected
credential stores, and temporary config directories — it never touches your
real Keychain or real config directory. Unit tests cover auth precedence,
config-permission/symlink checks, redaction/masking, and API
request/response fixture parsing.

For manual smoke runs that must not touch the real Keychain or config, use
the test seam: `SONIOX_FORCE_CONFIG_BACKEND=1` skips the OS keychain
(config-file backend only), and `SONIOX_CONFIG_DIR=<path>` overrides the
config directory (taking precedence over `XDG_CONFIG_HOME`).

Live tests against the real Soniox API are marked `#[ignore]` and are gated on
the `SONIOX_API_KEY` environment variable — they are skipped unless you opt in
explicitly:

```sh
SONIOX_API_KEY=… cargo test -- --ignored
```

Use a throwaway key/project for live tests; they make real, billable requests.

## For coding agents

The CLI is built to be driven by agents: data on stdout, progress on
stderr, stable exit codes (`0` ok, `1` auth/storage/API failure, `2` usage
error), and machine-readable modes everywhere — `auth status --json`,
`doctor [--online] [--json]` (auth source, config permissions, optional
`GET /v1/models` probe), `models --json`, `transcribe --json`, and
`completions <shell>`. `AGENTS.md` in this repo documents the exact
contract (including the hermetic `SONIOX_FORCE_CONFIG_BACKEND=1` +
`SONIOX_CONFIG_DIR` test seam).

### MCP server

`soniox mcp serve` runs an MCP server over stdio (newline-delimited
JSON-RPC; stdout is protocol-only). Tools:

| Tool | What it does |
| --- | --- |
| `soniox_auth_status` | Local auth check — source + masked key, no network, never the full key. |
| `soniox_models` | `GET /v1/models` for a region (also validates the key). |
| `soniox_transcribe_file` | Transcribe a local audio file; returns transcript text (+ optional raw token JSON). |
| `soniox_transcribe_url` | Transcribe a public http(s) audio URL; same result shape. |

Connect it from any MCP client — the repo ships a ready `.mcp.json`:

```json
{
  "mcpServers": {
    "soniox": { "command": "soniox", "args": ["mcp", "serve"] }
  }
}
```

If your MCP client cannot find `soniox` (GUI clients often have a minimal
`PATH`), use the absolute path to the installed binary instead, e.g.
`/Users/you/.cargo/bin/soniox`.

Claude Code: `claude mcp add soniox -- soniox mcp serve`.
OpenCode (`opencode.json`): add under `mcp.servers`:

```json
"soniox": { "type": "local", "command": ["soniox", "mcp", "serve"] }
```

The key stays local (env > Keychain > config file) and is never exposed
to the agent or printed in tool results.

## Roadmap

Not part of v1 — planned for later versions:

- **Real-time WebSocket streaming** — connect to
  `wss://stt-rt.soniox.com/transcribe-websocket` with model `stt-rt-v6`,
  sending the session configuration as the first message and handling final
  tokens distinctly from interim results.
- **Microphone capture** — stream from the mic into the real-time endpoint.
- **Temporary keys** — mint short-lived keys via
  `POST /v1/auth/temporary-api-key` for browser/app clients, instead of
  embedding a long-lived key.

## Troubleshooting

| Symptom | Likely cause | Fix |
| --- | --- | --- |
| `401` unauthenticated | No key resolvable (env, Keychain, and config all empty), an invalid/expired/revoked key, or a key that belongs to a different region/project than the endpoint being called. A `snx_temp_…` temporary key is also rejected before the request. | Run `soniox auth status` to see which source wins; `soniox auth login` with a regular key; make sure `--region` matches the key's project. Rotate the key in the Soniox Console if it may have been revoked. |
| `402` balance | The project has insufficient balance/quota for the request. | Top up billing for the project in the Soniox Console, and check you are calling the region that project lives in. |
| `429` `limit_exceeded` | Rate limit, concurrency limit, or quota for the project/region has been exceeded. | Wait and retry; reduce parallel jobs. If it persists, check usage and limits for the project in the Console. |
| Refusal mentioning config permissions | The config directory or `config.json` reported by `soniox doctor` (`config_path`) has permissions looser than `0700`/`0600`, or the path is a symlink. The CLI fails closed rather than reading a broadly readable credential file. | On macOS: `chmod 700 ~/Library/Application Support/soniox && chmod 600 ~/Library/Application Support/soniox/config.json`. Run `soniox doctor` to print the actual `config_path` on your platform (Linux: `${XDG_CONFIG_HOME:-~/.config}/soniox/config.json`), fix that path, replace any symlink with a regular file/directory, then retry. |
| Keychain unavailable | macOS Keychain could not be used (access prompt denied, keychain locked, or a non-macOS/headless environment). | The CLI falls back to the config file under `dirs::config_dir()` (macOS: `~/Library/Application Support/soniox/config.json`; Linux: `${XDG_CONFIG_HOME:-~/.config}/soniox/config.json`; mode `0600` in a `0700` directory; `soniox doctor` prints the actual `config_path`). Alternatively, export `SONIOX_API_KEY` for the process and skip stored credentials entirely. |

## Unofficial / disclaimer

This is an **unofficial, personal project**. It is not affiliated with,
endorsed by, or sponsored by Soniox or any of its subsidiaries, and Soniox
has not reviewed or approved it. "Soniox" and related names and logos are
trademarks of their respective owners; their use here is descriptive only
and implies no association.

The software is provided **"as is", without warranty of any kind**, express
or implied, including but not limited to the warranties of merchantability,
fitness for a particular purpose, and non-infringement. To the maximum
extent permitted by applicable law, **the author accepts no liability** for
any claim, damages, or other loss — direct, indirect, incidental, or
consequential — arising from the use of, or inability to use, this software,
including but not limited to API costs, quota/balance exhaustion, data loss,
or incorrect transcripts. Use it at your own risk, keep your API key secret,
and review your Soniox project's regional data-residency settings before
sending audio.

## License

Licensed under the Apache License, Version 2.0 — see [LICENSE](LICENSE).

Release history: [CHANGELOG](CHANGELOG.md).
