# Changelog

All notable changes to this project are documented here. This project
follows [Semantic Versioning](https://semver.org/).

## [1.0.0] - 2026-12-18

Initial public release. Unofficial Soniox CLI (Rust), not affiliated with
Soniox.

### Features

- Secure local auth: `auth login|status|logout` with OS Keychain first,
  fail-closed `0600` config-file fallback, `SONIOX_API_KEY` env override.
  Keys masked everywhere, never accepted via command-line arguments.
  Prompt-free presence checks: `auth status --no-prompt`.
- `doctor` diagnostics (auth source, config permissions/path, binary
  signature check, optional online probe) with `--json` output.
- `models`: compact summary by default with `--filter/--mode/--lang/--limit`
  filters; `--full` returns the raw `/v1/models` response.
- `transcribe`: async file/URL transcription with language hints, speaker
  diarization, language identification, one/two-way translation, JSON
  output, and server-side cleanup.
- Text-to-speech: `tts voices` (accent/gender/age filters, cursor
  pagination) and `tts speak` (REST generation to wav/mp3 files).
- MCP server (`soniox mcp serve`, stdio): `soniox_auth_status`,
  `soniox_models`, `soniox_transcribe_file`, `soniox_transcribe_url`,
  `soniox_tts_voices`, `soniox_tts_speak`.
- Agent-ready surfaces: `--json` modes, documented exit codes (`0/1/2`),
  shell completions, `AGENTS.md`, and a copy-paste agent install prompt
  (`docs/AGENT_INSTALL.md`).
- Keychain-prompt minimization: short-circuit ResolveMode resolution,
  `SONIOX_KEYCHAIN_PROMPT=deny` default in MCP serve, stable-identity
  signing via `make sign`.

### Notes

- Default `models` output changed from raw JSON to a human summary
  (`--full` restores raw output).
- macOS config path is `~/Library/Application Support/soniox/config.json`
  (via `dirs::config_dir`); Linux is `~/.config/soniox/config.json`.