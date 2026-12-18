# AGENTS.md — soniox-cli

Unofficial Soniox CLI. Only prompted-once lessons + internal contracts here; README/code show the rest.

## Why (don't undo)

- **No output walls.** `models` default = summary, raw only `--full`: raw `/v1/models` = 13 models × 63 languages. Discovery via `--filter/--mode/--lang/--limit`; MCP `detail=summary|full`.
- **Keychain prompts are the enemy.** Unsigned binary = new cdhash per rebuild = new "app" to Keychain ACL; Allow = once, Always Allow = per-cdhash. Hence: canonical `~/.cargo/bin/soniox` only vs real key (`target/*` builds: hermetic only); Operational resolve short-circuits env→keychain→config, zero probes when env wins; presence via peek/`--no-prompt` (attributes-only, masked only from env); MCP serve `SONIOX_KEYCHAIN_PROMPT=deny` default; durable fix = stable signing identity (`make sign`), `doctor` warns when adhoc.
- **TTS host differs.** `POST /tts` lives on `tts-rt.soniox.com` (regional `tts-rt.*`), NOT the `api.*` host (404 there). Voices: `GET /v1/shared-voices` on api host, accent-filterable, cursor-paginated (200+ voices; a voice literally named Taras exists).
- **Config path:** macOS `~/Library/Application Support/soniox/config.json` (`dirs::config_dir`), NOT `~/.config/…` (Linux only). Trust `doctor` `config_path` over memory.

## Contracts

- Key: never chat / argv / full-print; masked `••••last4` only, everywhere incl. errors/tests. Real key never committed.
- Tests hermetic: fake tokens, injected stores, temp config (`SONIOX_FORCE_CONFIG_BACKEND=1 SONIOX_CONFIG_DIR=<tmp>`); assert token absent from all output.
- Exit `0|1|2`; stdout = data, stderr = progress; `--json` everywhere.
- MCP: `structuredContent` out, `isError` redacted, `-32602` invalid args/unknown tool, progress heartbeats on long calls.
- Modules: `main` CLI/exit · `mcp` protocol · `auth` `resolve_auth_with(Operational|Full)`/`peek_auth` · `config` · `client` REST+`summarize_models` · `transcribe` flow. Reuse auth/polling, no duplicates.