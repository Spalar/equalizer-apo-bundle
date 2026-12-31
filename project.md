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
