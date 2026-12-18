# soniox-cli

Unofficial command-line client for the [Soniox](https://soniox.com) speech APIs:
local API-key storage, model listing, and async file/URL transcription.
Built in Rust (rustls — no native-tls).

## Build

```bash
cargo build --release   # binary at target/release/soniox
cargo install --path .  # installs `soniox` into ~/.cargo/bin
```

Requires a stable Rust toolchain (developed on rustc 1.99.1).

## Authentication

There is no Soniox login/OAuth endpoint: "login" here means storing your API
key locally. There is also no server-side revoke — `auth logout` only deletes
the local copy.

Key resolution precedence (highest first):

1. Environment variable `SONIOX_API_KEY` (non-empty; used as-is, never persisted by resolution).
2. OS keychain — service `soniox-cli`, account `default` (via the `keyring` crate).
3. Config file `${XDG_CONFIG_HOME:-~/.config}/soniox/config.json`
   (`{"version":1,"api_key":"…"}`), written atomically with mode `0600` in a
   `0700` directory. On read, a symlink or any group/other permission bit
   (`chmod 600` otherwise) makes the CLI refuse the token and warn; a malformed
   file is treated as absent (re-run `auth login`). File contents are never echoed.

`auth login` tries the keychain first (and removes any config-file token on
success); if the keychain is unavailable it falls back to the config file
with a warning. Keys are validated before storage: non-empty, no internal
whitespace, ≤ 1024 chars, and temporary `snx_temp_…` keys are rejected.
The full key is never printed — only `••••` + last 4 characters — and there is
no `--api-key` flag (it would leak into shell history / process lists).

### Commands

```bash
soniox auth login                 # interactive hidden prompt (TTY on stdin; prompt on stderr)
soniox auth login --from-env      # copy $SONIOX_API_KEY into storage
soniox auth login --from-env VAR  # copy $VAR into storage
soniox auth login --from-stdin    # read first line of stdin (trimmed)

soniox auth status                # human-readable, masked (exit 1 if not authenticated)
soniox auth status --json         # {"authenticated":…,"source":…,"masked":…,"env_override":…,"stored":[…]}

soniox auth logout                # delete keychain AND config-file copies (idempotent)
```

Exit codes: `0` ok, `1` auth/storage/API failure, `2` usage error.
If `SONIOX_API_KEY` is set, `auth logout` warns that the env var still applies.

### Test seam (hermetic runs)

For CI/tests/smoke runs that must not touch the real keychain or real
`~/.config`:

```bash
SONIOX_FORCE_CONFIG_BACKEND=1 SONIOX_CONFIG_DIR=/tmp/soniox-test/cfg soniox auth ...
```

- `SONIOX_FORCE_CONFIG_BACKEND=1` skips the OS keychain entirely (resolution,
  login, and logout use the config file only).
- `SONIOX_CONFIG_DIR=<path>` overrides the config directory (takes precedence over `XDG_CONFIG_HOME`).

Unit tests use injected stores/env and never touch the real keychain or config dir.

## Models

```bash
soniox models                     # GET /v1/models, pretty JSON (cheap key probe: 401 = bad key)
soniox models --region eu         # us (default) | eu | jp | in
```

Regional REST endpoints: US `api.soniox.com`, EU `api.eu.soniox.com`,
JP `api.jp.soniox.com`, IN `api.in.soniox.com`.
Auth is `Authorization: Bearer <key>`.

## Transcribe

```bash
soniox transcribe recording.mp3
soniox transcribe recording.mp3 -o transcript.txt
soniox transcribe https://example.com/audio.mp3 --lang en --lang de --lang-strict
soniox transcribe recording.mp3 --diarize --lang-id
soniox transcribe recording.mp3 --translate-to es
soniox transcribe recording.mp3 --translate-two-way en,fr
soniox transcribe recording.mp3 --model stt-async-v6 --timeout 900 --region eu
soniox transcribe recording.mp3 --json          # raw transcript JSON instead of text
soniox transcribe recording.mp3 --keep          # don't delete server-side file/transcription
```

Flow: local file → `POST /v1/files` (multipart) → `POST /v1/transcriptions`
(current model `stt-async-v6`) → poll `GET /v1/transcriptions/{id}`
(2s backoff growing to 10s, default timeout 600s) →
`GET /v1/transcriptions/{id}/transcript`. URLs skip the upload step.
Unless `--keep` is given, the transcription and then the uploaded file are
deleted after a terminal state (deleting the file earlier would fail the job;
on timeout nothing is deleted and the ids are printed to stderr).
Progress goes to stderr only; the transcript (or `--json` payload) goes to
stdout or the `-o` file.

API errors surface as `Soniox API error HTTP <code> [<error_type>] <message>
(request_id: …)`; error text is redacted against the exact token.

## Development

```bash
cargo test                        # unit tests (masking, validation, precedence,
                                  # config perms/atomicity, JSON fixtures)
cargo test -- --ignored           # live probe; needs SONIOX_API_KEY in env
                                  # (ignored without it — no network call is made)
```

Layout: `src/main.rs` (clap CLI + exit codes), `src/auth.rs` (key type,
backends, precedence), `src/config.rs` (config file), `src/client.rs`
(REST client + regions + error parsing), `src/transcribe.rs` (async flow).

## Roadmap (not in v1)

- Realtime WebSocket streaming transcription (minting/using a WebSocket ticket, then streaming audio/glasses).
- Microphone capture via `cpal` for live dictation.
- Temporary-key (`snx_temp_…`) minting flow — v1 deliberately refuses to store temporary keys.
