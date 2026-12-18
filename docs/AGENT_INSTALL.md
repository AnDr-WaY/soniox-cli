# Install Soniox CLI with your coding agent

Unofficial project — not affiliated with, endorsed by, or sponsored by
Soniox. Provided "as is", without warranty; see the disclaimer in
[README.md](../README.md).

## Copy-paste prompt

Copy everything in the block below into your coding agent (Claude Code,
OpenCode, Codex, Cursor, …):

```text
Install the unofficial Soniox CLI for me: clone the repo with `gh repo clone AnDr-WaY/soniox-cli` (or `git clone https://github.com/AnDr-WaY/soniox-cli`). Build and install it with `cargo install --path .`, verify `soniox --version` and `soniox doctor --json`, wire the MCP server (`soniox mcp serve`) into your own MCP config, and run `soniox models` once to confirm the summary output. NEVER ask me for my API key in chat and never pass a key as a command-line argument — if `soniox auth status` shows unauthenticated, stop and tell me to run `soniox auth login` myself in a terminal, then re-run verification.
```

## What the agent should do (the prompt, expanded)

1. **Clone.** `gh repo clone AnDr-WaY/soniox-cli` or
   `git clone https://github.com/AnDr-WaY/soniox-cli` (public repo; `gh` is
   convenient but not required).
2. **Build and install.** `cargo build --release` then
   `cargo install --path .` — this puts one canonical binary at
   `~/.cargo/bin/soniox`. Always use that path afterwards (macOS Keychain
   trusts binaries by path/code identity; mixing `target/release/soniox`
   and the installed copy causes repeated password prompts). Then sign the
   installed binary so Keychain trust survives reinstalls: create a
   self-signed Code Signing certificate named `soniox-cli` in Keychain
   Access (once), then run `make sign` after every `cargo install`
   (fallback: `codesign --force -s "soniox-cli" ~/.cargo/bin/soniox`).
3. **Verify basics (the Keychain may prompt).** `soniox --version`,
   `soniox --help`. Note that `soniox auth status` and `soniox doctor
   --json` enumerate the Keychain and may prompt once per process — that
   is expected. Install ONE canonical binary (`cargo install`, step 2) so
   prompts refer to a single path; if a prompt appears during
   agent-driven verification, tell the user to click **Always Allow** for
   `~/.cargo/bin/soniox` (Allow trusts one process only, and unsigned
   rebuilds re-prompt; `make sign` keeps trust across reinstalls).
   Prefer the env/config seam for headless verification so no prompt is
   needed (`SONIOX_API_KEY=…` or `SONIOX_FORCE_CONFIG_BACKEND=1`); the
   doctor report's `binary_signature` check shows whether the binary is
   signed with a stable identity. If `authenticated` is `false`, STOP
   before any API call and tell the user to run `soniox auth login`
   themselves in a terminal. Never ask for the key in chat, never accept
   a key as an argument, never echo a key. Masked form (`••••last4`) only.
4. **Verify (with key).** After the user logs in: `soniox doctor --online`
   should end with an `ok` api_probe; `soniox models` should print the
   short summary (13 models, one line each); `soniox models --lang en
   --mode async` narrows it. If the user clicks a macOS Keychain prompt,
   they should choose **Always Allow** for `~/.cargo/bin/soniox`.
5. **Wire the MCP server** into the agent's own config so the agent can
   call `soniox_auth_status`, `soniox_models`, `soniox_transcribe_file`,
   and `soniox_transcribe_url` directly. Examples:
   - OpenCode (`opencode.json`): `"soniox": { "type": "local", "command": ["soniox", "mcp", "serve"] }` under `mcp.servers` (or an absolute path to `~/.cargo/bin/soniox`).
   - Claude Code: `claude mcp add soniox -- soniox mcp serve`
   - Generic clients: use the `.mcp.json` shipped in this repo.
6. **Smoke test.** `cargo test` in the repo is hermetic (fake tokens only)
   and must pass. Optionally transcribe a tiny generated sample:
   `say -o /tmp/hello.aiff "Hello, this is a test."` then
   `soniox transcribe /tmp/hello.aiff` and confirm the transcript text.
7. **Report back:** installed binary path/version, MCP registered yes/no,
   auth source (masked) or "pending user login", and any failures verbatim
   (redacted — API errors include `error_type` and `request_id`).