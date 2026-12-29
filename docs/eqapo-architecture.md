# Equalizer APO architecture

This document describes how the shared Rust engine reads and writes Equalizer APO state. Linux tests use the in-process simulator. Windows later binds the same traits to Win32.

## config.txt

Equalizer APO loads `config.txt` from its install `ConfigPath` (typically `C:\Program Files\EqualizerAPO\config\config.txt`). The elevated helper derives that path from the installed ConfigPath or install directory. IPC and HTTP never supply a config path.

`EqConfig` holds:

- `enabled` — master on/bypass
- `preamp` — dB, clamped to `[-30, +30]`
- `Band15` | `Band31` | `Variable`
- `bands` — frequency Hz clamped to `[20, 20000]`, gain dB clamped to `[-30, +30]`
- `preset_name`

Managed directives are `Preamp`, `GraphicEQ`, `Filter` (variable peaking bands), and the `# EqApoModern` comment block that stores enabled, mode, and preset. Unrelated lines (Include, Device, Channel, custom filters) are preserved.

Writes are serialized. The engine saves the original bytes first, writes a sibling temp file, then replaces `config.txt`. A failed replacement leaves the previous bytes. Empty or corrupt files parse to a safe default (enabled, 0 dB preamp, flat 15-band). Out-of-range gains are clamped rather than rejected at the engine; the HTTP API still rejects bodies over 64 KiB, non-objects, more than 64 variable bands, `preset_name` over 64 characters, and device ids over 256 characters.

The live response curve sums preamp with interpolated band gains at the requested frequencies.

## FxProperties modes and five toggles

Each playback or capture endpoint stores APO CLSIDs under:

`HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\{Render|Capture}\{endpoint}\FxProperties`

Modes:

| Mode | Slots |
| --- | --- |
| `LfxGfx` | Pre-mix LFX `{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},1` and post-mix GFX `,2` |
| `SfxMfx` | Stream SFX `,5` and mode MFX `,6` |
| `SfxEfx` | Stream SFX `,5` and endpoint EFX `,7` |

Equalizer APO wrapper CLSIDs are pre-mix `{EACD2258-FCAC-4FF4-B36D-419E924A6D79}` and post-mix `{EC1CC9CE-FAED-4822-828A-82A81A6F018F}`. Child APO chains keep the original effect CLSIDs.

Five troubleshooting toggles:

1. Install APO as pre-mix (LFX/SFX)
2. Use original APO as pre-mix
3. Install APO as post-mix (GFX/MFX/EFX)
4. Use original APO as post-mix
5. Allow silent buffer modification

`ApoRegistryBackend` lists devices, snapshots, applies, restores, and verifies the wrapper hook. Snapshot and journal happen before mutation. Unrelated values, owner, and ACLs stay intact. Detach or failure restores the exact prior entries, including absent SFX/MFX/EFX keys.

## ACL backup and restore

Snapshots, journals, and config backups live in admin-only `%PROGRAMDATA%\EqApoModern\state`, never `%LOCALAPPDATA%`. Restore is refused when the owner or ACL is not administrative or a reparse point is present. A tampered or user-writable journal yields zero registry and config writes.

The simulator records owner (`TrustedInstaller` on the `prior` fixture), an admin-write ACL, original LFX/GFX CLSIDs, and child chains so rollback can be compared byte-for-byte.

## Audio restart

`AudioServiceRestarter::restart_audio_stack(device_id)` restarts `Audiosrv` and `AudioEndpointBuilder` with up to three lock retries. Errors are typed: `UacCancelled`, `ServiceLocked`, `VerificationFailed`. After restart the engine checks that the APO hook matches the expected active or detached state.

`apply_with_rollback` snapshots FxProperties and config, applies, restarts, and restores both automatically on failure. Interruption or error recovers config bytes, registry, and running services, verifies readback, and keeps the journal when recovery is incomplete.

The Auto Wizard pins the selected playback endpoint, cycles `LfxGfx` → `SfxEfx` → `SfxMfx`, and after each restart plays bypass then EQ on that ID only. There is no default-device fallback. Cancel, device removal, or exhausting all three modes restores the pre-wizard state.

## Simulator faults

The HTTP simulator (`0.0.0.0:4174`) exposes `POST /api/sim/fault` and `PUT /api/sim/state`. Injectable faults: `uac_cancel`, `service_lock`, `all_modes_fail`, `installer_present`, `installer_failure`, `endpoint_removed`, `write_failure`. Native hosts do not expose fixtures or these routes.

JSON logs rotate at 3 × 5 MB under `%LOCALAPPDATA%\EqApoModern\logs` and record config writes, FxProperties changes, SCM restarts, wizard steps, and installer progress. There is no telemetry.
