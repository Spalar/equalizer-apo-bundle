# EQ APO Application

A modern Windows wrapper for Equalizer APO. One installer bundles the unmodified Equalizer APO engine (`/S`) with a 2-tab tray app that can restart Windows Audio without a reboot and guide setup with a live-audio Auto Wizard.

The tray app has two tabs, Equalizer and Devices & Setup. `/installer` is a separate showcase, not a third tab.

## Architecture

- `crates/eqapo-core` holds config.txt, registry, audio restart, Auto Wizard, and the in-process simulator.
- `crates/eqapo-sim-server` serves the same JSON as Tauri IPC on `0.0.0.0:4174`.
- `crates/eqapo-win` binds Win32 registry, SCM, WASAPI, and the bundle installer state machine.
- `src-tauri` is the unelevated Windows host. Only `eqapo-bootstrap` exposes installer IPC. The installed app never does.
- `ui/` is the Vite/React UI for the 2-tab app and `/installer`.
- `packaging/windows` pins the Equalizer APO 1.4.2 payload and builds the NSIS bundle.

The elevated helper derives `config.txt` from the installed Equalizer APO ConfigPath or install directory. IPC and HTTP never supply that path. There is no telemetry.

## License

This application's source is MIT licensed. See [LICENSE](LICENSE).

Equalizer APO is a separate GPL-2.0 project. This repository does not link Equalizer APO as a library or copy its source. Packaging bundles the official unmodified Equalizer APO installer, verifies it with SHA-256, invokes it silently with `/S`, and distributes the matching source archive and [third-party notices](packaging/windows/THIRD_PARTY_LICENSES.md) alongside the bundle.

## Linux simulator

Linux CI does not run Win32, UAC, or NSIS. For local use, map the hostname `rust` to `127.0.0.1` in your local hosts configuration first. The Flowstate service network already resolves `rust` to the simulator. Run the simulator in the first terminal from the repository root.

```
cargo test --workspace --locked --offline
cargo test --offline --locked -p eqapo-win --test win_contract_tests
cargo build --offline --locked --bin eqapo-sim-server
./target/debug/eqapo-sim-server
```

Leave it running. In a second terminal at the repository root run

```
npm --prefix ui ci --ignore-scripts
npm --prefix ui run build
npm --prefix ui run preview
```

Open `http://127.0.0.1:3000` for the app and `http://127.0.0.1:3000/installer` for the showcase. Vite proxies `/api` to the simulator.

On Windows the same UI can run against the simulator with `eqapo-modern --backend=sim`. That flag does not touch the registry or Windows Audio.

Linux checks:

- `cargo test --workspace --locked --offline`
- `npm --prefix ui ci --ignore-scripts && npm --prefix ui run build && node packaging/verify-bundle.mjs`
- Journey suite under `tests/journeys`

## Windows bundle

For a manual GitHub Actions build, set the independently reviewed source digest as the repository variable `APO_SOURCE_SHA256` or enter it in `apo_source_sha256` when you select **Actions → Build Windows Installer → Run workflow**. The input takes precedence. Download the **windows-installer** artifact from the completed run for `EqApoModern-Setup.exe`, the matching GPL-2.0 source archive, third-party notices and `Cargo.lock`. Pushing workflow updates requires **Workflows: Read and write** token permission. To undo the change, revert the workflow commit.

Use a clean Windows x64 checkout with Node 22, npm, Rust MSVC, PowerShell 5.1, NSIS 3.11, Windows SDK and WebView2 Evergreen. Cargo must reach the approved sparse index at `https://index.crates.io`. Use a clean Cargo environment without configuration files or registry overrides.

1. Place the official `EqualizerAPO-x64-1.4.2.exe` in `packaging/windows/payload` or `$env:PayloadDir`.
2. Confirm its SHA-256 is `7403be7427bbe1936a40dded082829b6e217fc4f5990fee5cba501f0ae055afa`.
3. Put the reviewed complete corresponding source in the same folder as `EqualizerAPO-1.4.2-source.zip`. Check it against the exact binary release, including build scripts, license and notices. Set `$env:APO_SOURCE_SHA256` to the independently approved archive digest.
4. From the repository root run `powershell -File packaging/windows/build-bundle.ps1`.

The script checks both payloads, installs locked UI dependencies, builds the UI, generates `src-tauri/Cargo.lock` when absent, runs `cargo metadata --locked --format-version 1`, builds locked release bins, verifies `eqapo-modern.exe`, `eqapo-bootstrap.exe`, `eqapo-setup.exe`, and `eqapo-elevated-helper.exe`, then builds the NSIS bundle. Optional signing runs when `SIGNTOOL` and `SIGN_CERT` are set. The NSIS stub extracts a temporary unelevated bootstrap, which verifies payloads, runs Equalizer APO `/S` only when needed, installs the app, and launches Auto Wizard only after success.

Keep `dist/Cargo.lock` with the build record and reuse it as `src-tauri/Cargo.lock` for subsequent builds. Distribute `dist/EqApoModern-Setup.exe`, `dist/EqualizerAPO-1.4.2-source.zip` and `dist/THIRD_PARTY_LICENSES.md` together. The executable contains the separate unmodified APO installer. The staged helper is pinned into the host before the host is frozen for setup. The bootstrap pins these exact files and the setup worker.

## Windows release checklist

Run these on a disposable Windows VM. Block release if any step fails.

- From a clean checkout without UI output or a host lock, verify a complete build and retained lock. Verify that a Cargo source replacement, wrong registry, invalid lock, inaccessible index, missing archive or wrong digest stops the build before NSIS.
- Start two copies with `/D=` pointing at a disposable directory containing a sentinel. Verify distinct temporary folders, unelevated bootstrap processes, preserved sentinel and cleanup on success, cancel and failure. A missing bootstrap must return failure.
- Check installer IPC on the bootstrap and confirm the installed app refuses it. Check stage events and protected worker verification before elevation, and confirm no launch on cancellation or failure.
- Verify that the archive and notices are readable beside the executable after setup closes.
- Hardware: x64 Windows with a playback device and speakers or headphones.
- Mismatch rejection: replace the payload with a different file and confirm setup stops before `/S` and installs nothing.
- Fresh install: clean VM, run the bundle, accept UAC, confirm Equalizer APO and EQ APO, then Launch App & Auto Wizard.
- Rerun: install again with Equalizer APO already present and confirm `/S` is skipped.
- Uninstall: remove the app and confirm only its own startup value is cleared.
- Atomic writes: change a band and confirm `config.txt` write stays under 50 ms.
- UAC cancel: refuse the prompt and confirm settings stay unchanged.
- SmartScreen: note the prompt on an unsigned build; signed builds use the optional signtool hook.
- Audio restart: Apply & Restart Audio finishes without a PC reboot and within 10 s.
- Tray: working set stays under 40 MB.
- PerfMon and SCM timings belong on this checklist, not in Linux CI.
