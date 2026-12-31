import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {cpSync, existsSync, mkdtempSync, readFileSync, rmSync} from 'node:fs'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import test from 'node:test'

const verify = (cwd, ...args) =>
  execFileSync(process.execPath, ['packaging/verify-bundle.mjs', ...args], {cwd})

test('Windows host pins and bundle verification', () => {
  const manifest = readFileSync('src-tauri/Cargo.toml', 'utf8').split('\n').map(line => line.trim())
  for (const line of [
    'tauri-build = "=2.8.1"',
    'tauri = { version = "=2.13.1", features = ["tray-icon"] }',
    'serde = "=1.0.228"',
    'serde_json = "=1.0.157"',
    'eqapo-core = { path = "../crates/eqapo-core" }',
    'eqapo-win = { path = "../crates/eqapo-win" }',
    'default = ["custom-protocol"]',
    'custom-protocol = ["tauri/custom-protocol"]',
  ]) assert.ok(manifest.includes(line), line)
  assert.ok(readFileSync('src-tauri/Cargo.lock').length)
  verify('.')
  verify('.', '--workflow')
})

test('Windows verifies sources before generating and validating a missing lock', t => {
  const copy = mkdtempSync(join(tmpdir(), 'host-'))
  t.after(() => rmSync(copy, {recursive: true}))
  for (const path of ['packaging', 'crates', 'src-tauri/src', 'src-tauri/Cargo.toml', 'ui/src', 'README.md'])
    cpSync(path, join(copy, path), {recursive: true})
  assert.ok(!existsSync(join(copy, 'src-tauri/Cargo.lock')))
  verify(copy)
  const script = readFileSync(join(copy, 'packaging/windows/build-bundle.ps1'), 'utf8')
  let start = 0
  for (const step of [
    "Invoke-Checked 'bundle verification'",
    "if (-not (Test-Path -LiteralPath 'Cargo.lock')) {",
    '{ cargo generate-lockfile }',
    '$Metadata = cargo metadata --locked --format-version 1',
    "Fail 'cargo metadata failed'",
    'foreach ($Package in ($Metadata | ConvertFrom-Json).packages)',
    "$Package.source -cne 'registry+https://github.com/rust-lang/crates.io-index'",
    'Fail "Unapproved source',
  ]) {
    const index = script.indexOf(step, start)
    assert.ok(index >= 0, step)
    start = index + step.length
  }
})
