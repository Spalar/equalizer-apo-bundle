# EQ APO Application

## Feature: Windows installer build workflow

A manual GitHub Actions job builds and archives the installer with source, notices and lockfile.

### Decisions
- DEC-001: Gate workflow checks behind --workflow (because: Source copies without GitHub metadata must still pass packaging checks.)

### Constraints
- Build and upload Windows bundle: only .github/workflows/build-windows.yml jobs.build
- Check workflow safeguards: only packaging/verify-bundle.mjs verifyWorkflow

### Files
- .github/workflows/build-windows.yml
- packaging/verify-bundle.mjs
- README.md

## Feature: Windows Tauri host dependencies

Exact pins and the host lock select the Windows desktop runtime graph.

### Decisions
- DEC-001: Commit the separate host lock. (because: Keep the verified runtime and wry versions together across Windows builds.)

### Constraints
- Resolve the desktop host dependencies: only src-tauri/Cargo.toml [dependencies] and [build-dependencies]
- Select host and build dependencies: only src-tauri/Cargo.toml [dependencies] and [build-dependencies]
- Check locked dispatch and callback compatibility: only packaging/test-host.sh methods and callback checks
- Verify host pins and missing-lock recovery: only packaging/host.test.mjs verify

### Files
- src-tauri/Cargo.toml
- src-tauri/Cargo.lock
- packaging/test-host.sh
- packaging/host.test.mjs

## Feature: installation

### Decisions
- DEC-001: Validate the full ConfigPath before taking its parent. (because: An unsafe final component would otherwise disappear.)

### Constraints
- Read machine APO registration for setup: only crates/eqapo-win/src/registry_win.rs apo_present
- Validate the registered path and detect the APO DLL: only crates/eqapo-win/src/lib.rs lookup_apo
- Reject reparse points along the entire path: only crates/eqapo-win/src/lib.rs check_path

### Files
- crates/eqapo-win/src/lib.rs
- crates/eqapo-win/src/registry_win.rs
- crates/eqapo-win/tests/win_contract_tests.rs
