# AGENTS.md — soniox-cli

Unofficial Rust CLI for the Soniox speech APIs (not affiliated with Soniox).
This file is for coding agents driving or modifying this repo.

## Using the CLI (preferred for agents)

The binary is `soniox` (build: `cargo build --release`, or
`cargo install --path .`).

- **Never ask the user to paste an API key into chat**, and never pass a key
  as a CLI argument (shell history / `ps` leak). Auth is resolved locally:
  env `SONIOX_API_KEY` > macOS Keychain (`soniox-cli`/`default`) > config
  file `~/.config/soniox/config.json` (0600, fail-closed on loose perms).
- Machine-readable paths: `soniox auth status --json`,
  `soniox doctor [--json] [--online]`, `soniox models [--json]`,
  `soniox transcribe ... --json` (raw transcript JSON), shell completions via
  `soniox completions <bash|zsh|fish|powershell|elvish>`.
- Exit codes: `0` ok, `1` auth/storage/API failure, `2` usage error.
  Progress goes to stderr; data goes to stdout — safe to capture/pipe.
- `soniox auth login --from-env` or `--from-stdin` stores a key an agent
  already has in its environment. There is no server-side login/revoke.
- Hermetic test seam (never touches the real Keychain/`~/.config`):
  `SONIOX_FORCE_CONFIG_BACKEND=1 SONIOX_CONFIG_DIR=<tmpdir>`.

## MCP server

`soniox mcp serve` runs an MCP server over stdio (newline-delimited
JSON-RPC 2.0; stdout is protocol-only, logs to stderr). Tools:
`soniox_auth_status`, `soniox_models`, `soniox_transcribe_file`,
`soniox_transcribe_url`. `.mcp.json` in this repo wires it for compatible
clients. Tool results carry `structuredContent`; failures are `isError`
results with a redacted message, never the key.

## Modifying this repo

- `cargo test` must stay green. Tests are hermetic: fake tokens only
  (`fake-token-1234` → masked `••••1234`), injected stores/env, temp dirs.
  The one `#[ignore]`d live test needs a real `SONIOX_API_KEY` and is
  skipped without it — never commit a real key; tests must assert the full
  token appears in no output.
- Keep `src/main.rs` (CLI surface/exit codes), `src/mcp.rs` (MCP tools),
  `src/auth.rs` (key type/backends/precedence), `src/config.rs`,
  `src/client.rs` (REST), `src/transcribe.rs` (async flow) responsibilities
  separate; reuse `resolve_auth`/`transcribe::run` instead of duplicating
  auth or polling logic.
- README exists in English (`README.md`), Russian (`README.ru.md`), and
  Chinese (`README.zh.md`) — update all three when behavior changes.
  Keep the unofficial/no-liability disclaimer intact in every language.
- License: Apache-2.0 only (`LICENSE`). Keep the README badges in sync.