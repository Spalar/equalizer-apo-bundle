import {readFileSync, existsSync} from 'node:fs'
import {dirname, join} from 'node:path'
import {fileURLToPath} from 'node:url'

const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const read = (path) => readFileSync(join(root, path), 'utf8')
const fail = (message) => { console.error(message); process.exit(1) }

const required = [
  'packaging/windows/installer-manifest.json',
  'packaging/windows/build-bundle.ps1',
  'packaging/windows/bundle.nsi',
  'packaging/windows/THIRD_PARTY_LICENSES.md',
  'ui/src/InstallerView.tsx',
]
for (const path of required) if (!existsSync(join(root, path))) fail(`Missing ${path}`)

const manifest = JSON.parse(read('packaging/windows/installer-manifest.json'))
const apo = manifest.equalizer_apo
if (!apo || apo.silent_arg !== '/S') fail('Manifest is missing the Equalizer APO /S argument')
if (apo.sha256 !== '7403be7427bbe1936a40dded082829b6e217fc4f5990fee5cba501f0ae055afa')
  fail('Manifest SHA-256 pin does not match Chocolatey equalizerapo 1.4.2 checksum64')
if (apo.license !== 'GPL-2.0') fail('Manifest is missing GPL-2.0 attribution')
if (!apo.corresponding_source) fail('Manifest is missing corresponding source')

const build = read('packaging/windows/build-bundle.ps1')
const worker = read('crates/eqapo-win/src/installer.rs')
const notice = read('packaging/windows/THIRD_PARTY_LICENSES.md')
const nsis = read('packaging/windows/bundle.nsi')
const bootstrap = read('src-tauri/src/bin/eqapo-bootstrap.rs')
const host = read('src-tauri/src/lib.rs')
const routes = read('crates/eqapo-win/src/lib.rs').split('pub fn parse_request')[1].split('pub fn dispatch')[0]

function verify(build, worker, notice, nsis) {
  if (manifest.registry !== 'https://index.crates.io' || !build.includes("registry -cne 'https://index.crates.io'"))
    return 'Unapproved Cargo registry'
  if (!build.includes(apo.sha256) || !build.includes('Get-FileHash -LiteralPath $Path -Algorithm SHA256') ||
      !build.includes('if ((Hash $ApoFile) -ne $ApoPin) { Fail') ||
      !build.includes('if ((Hash (Join-Path $StageDir $File)) -ne $Pins[$File]) { Fail'))
    return 'Missing SHA-256 verification'
  if (!/Command::new\(sibling\(Apo\)\?\)\s*\.arg\("\/S"\)\s*\.status\(\)/.test(worker))
    return 'Worker must invoke the separate APO installer with /S'
  if (!notice.includes('Equalizer APO 1.4.2') || !notice.includes('GPL-2.0') ||
      apo.corresponding_source !== 'EqualizerAPO-1.4.2-source.zip' || !notice.includes(apo.corresponding_source) ||
      !build.includes('Stage $Source $OutDir $env:APO_SOURCE_SHA256') || !build.includes('Stage $Notice $OutDir'))
    return 'Missing GPL-2.0 attribution or separate source and notices'
  if (nsis.includes('$INSTDIR') || !nsis.includes('InitPluginsDir') || !nsis.includes('IfErrors launch_failed'))
    return 'Unsafe extraction or unchecked bootstrap'
  for (const file of [...manifest.artifacts,apo.file,'THIRD_PARTY_LICENSES.md'])
    if (!nsis.includes('bundle-stage\\'+file+'"')) return 'Missing NSIS input '+file
  let previous = -1
  for (const step of ['verify-bundle.mjs','Check-Config $CargoHome','ci --ignore-scripts','run build',
    'cargo metadata --locked','$env:EQAPO_HELPER_SHA256 = Hash $Helper','--bin eqapo-modern',
    'Stage $App $StageDir $env:EQAPO_APP_SHA256','--bins -p eqapo-win','$env:EQAPO_SETUP_SHA256 = Hash $Setup',
    'cargo build --release --locked --bins }','Stage $Lock $OutDir $LockPin','foreach ($File in $Pins.Keys)','& makensis']) {
    const position = build.indexOf(step)
    if (position<=previous) return 'Missing or out-of-order build step '+step
    previous = position
  }
}

const problem = verify(build,worker,notice,nsis)
if (problem) fail(problem)
for (const [index,marker] of [[0,'Get-FileHash'],[0,'Check-Config $CargoHome'],[0,'Stage $App'],[0,'-ne $ApoPin) { Fail'],[1,'.arg("/S")'],[2,'GPL-2.0'],[3,'InitPluginsDir']]) {
  const inputs = [build,worker,notice,nsis]
  inputs[index] = inputs[index].replaceAll(marker,'')
  if (!verify(...inputs)) fail('Verifier accepted removal of '+marker)
}
for (const op of ['status','start','reset','launch']) {
  if (!bootstrap.includes('/api/installer/'+op) || routes.includes('/api/installer') || host.includes('/api/installer'))
    fail('Installer IPC must be restricted to the bootstrap')
}
if (!read('ui/src/InstallerView.tsx').includes('GPL-2.0')) fail('Installer is missing GPL-2.0 attribution')

function verifyReadme(readme) {
  if (!readme.includes('MIT')) return 'README is missing the MIT license note'
  if (!readme.includes('## Linux simulator') || !readme.includes('Linux checks:'))
    return 'README is missing the Linux CI checks section'
  if (!readme.includes('## Windows release checklist'))
    return 'README is missing the Windows release checklist'
  if (readme.indexOf('Linux checks:') >= readme.indexOf('## Windows release checklist'))
    return 'README must keep Linux CI checks distinct from the Windows release checklist'
}

const readme = read('README.md')
const readmeProblem = verifyReadme(readme)
if (readmeProblem) fail(readmeProblem)
for (const marker of ['MIT', '## Linux simulator', 'Linux checks:', '## Windows release checklist']) {
  if (!verifyReadme(readme.replaceAll(marker, ''))) fail('Verifier accepted removal of ' + marker)
}

const outputs = ['EqApoModern-Setup.exe', apo.corresponding_source, 'THIRD_PARTY_LICENSES.md', 'Cargo.lock']
  .map(file => 'dist/' + file)

// Allow only the reviewed YAML structure and commands. Extra steps could override
// the digest or Cargo environment even if all required steps were still present.
function verifyWorkflow(workflow) {
  const lines = workflow.split(/\r?\n/).filter(line => line.trim())
  const action = name => new RegExp('^      - uses: actions/' + name + '@[0-9a-f]{40} # v[0-9]+(?:[.][0-9]+)*$')
  const checked = '          if ($LASTEXITCODE) { exit $LASTEXITCODE }'
  const download = (remote, local) =>
    '          curl.exe --fail --silent --show-error --location --retry 3 --output "$env:PayloadDir/' +
    local + '" "$base/' + remote + '/download"'
  const expected = [
    'name: Build Windows Installer',
    'on:', '  workflow_dispatch:', '    inputs:', '      apo_source_sha256:',
    /^        description: [A-Za-z0-9 -]+$/, '        required: false', '        type: string',
    'permissions:', '  contents: read',
    'concurrency:', '  group: ${{ github.workflow }}-${{ github.ref }}', '  cancel-in-progress: false',
    'jobs:', '  build:', '    runs-on: windows-latest', '    timeout-minutes: 45', '    steps:',
    action('checkout'), '        with:', '          persist-credentials: false',
    action('setup-node'), '        with:', '          node-version: 22',
    '      - name: Install NSIS', '        run: |',
    '          choco install nsis --version=3.11 --no-progress -y', checked,
    "          'C:\\Program Files (x86)\\NSIS' >> $env:GITHUB_PATH",
    /^      - name: [A-Za-z ,]+$/, '        env:',
    '          APO_SOURCE_SHA256: ${{ inputs.apo_source_sha256 || vars.APO_SOURCE_SHA256 }}',
    '        run: |',
    "          if ($env:APO_SOURCE_SHA256 -cnotmatch '\\A[0-9A-Fa-f]{64}\\z') {",
    /^            throw '[A-Za-z0-9 _-]+'$/, '          }',
    '          makensis /VERSION', checked,
    "          Get-ChildItem Env: | Where-Object Name -Match '^CARGO_(REGISTR|SOURCE_|TARGET_DIR|BUILD_TARGET)' | Remove-Item",
    '          $env:CARGO_HOME = "$env:RUNNER_TEMP\\cargo-home"',
    '          New-Item -ItemType Directory -Path $env:CARGO_HOME | Out-Null',
    "          $env:PayloadDir = 'packaging/windows/payload'",
    '          New-Item -ItemType Directory -Force -Path $env:PayloadDir | Out-Null',
    "          $base = 'https://sourceforge.net/projects/equalizerapo/files/1.4.2'",
    download('EqualizerAPO-x64-1.4.2.exe', apo.file), checked,
    download('EqualizerAPO-src-1.4.2.zip', apo.corresponding_source), checked,
    /^          Write-Host '[A-Za-z ]+'$/,
    '          powershell -NoProfile -ExecutionPolicy Bypass -File packaging/windows/build-bundle.ps1', checked,
    '          Get-Item ' + outputs.join(', '),
    action('upload-artifact'), '        with:', '          name: windows-installer',
    '          if-no-files-found: error', '          path: |', ...outputs.map(path => '            ' + path),
  ]
  const mismatch = expected.findIndex((rule, i) => typeof rule === 'string' ? lines[i] !== rule : !rule.test(lines[i]))
  if (mismatch >= 0) return 'Expected Windows workflow line ' + expected[mismatch]
  if (lines.length !== expected.length) return 'Unexpected Windows workflow content'
}

if (process.argv.includes('--workflow')) {
  const path = '.github/workflows/build-windows.yml'
  if (!existsSync(join(root, path))) fail('Missing ' + path)
  const workflow = read(path)
  const error = verifyWorkflow(workflow)
  if (error) fail(error)
  if (!build.includes('(Hash $Source) -ne $env:APO_SOURCE_SHA256')) fail('Missing source digest comparison')
  const guide = readme.split('## Windows bundle')[1]?.split('## Windows release checklist')[0]
  for (const marker of ['manual', 'reviewed', 'APO_SOURCE_SHA256', 'apo_source_sha256', 'repository variable',
    'Build Windows Installer', 'Run workflow', 'windows-installer', 'EqApoModern-Setup.exe', 'GPL-2.0',
    'notices', 'Cargo.lock', 'Workflows: Read and write']) {
    if (!guide?.includes(marker)) fail('Missing Windows workflow instructions for ' + marker)
  }
  for (const [marker, replacement = ''] of [
    ['on:', 'on:\n  push:'], ['workflow_dispatch:'], ['windows-latest'], ['contents: read'],
    [/@[0-9a-f]{40}/, '@v4'], ['actions/checkout', 'other/checkout'], ['node-version: 22'],
    ['--version=3.11'], ['GITHUB_PATH'], ['makensis /VERSION'], ['env:'], ['vars.APO_SOURCE_SHA256'],
    ['-cnotmatch'], ['\\z', '$'], ['throw '], ['--location'], ['--retry 3'], ['sourceforge.net'],
    ['REGISTR'], ['SOURCE_|'], ['TARGET_DIR'], ['BUILD_TARGET'], ['cargo-home'],
    ['build-bundle.ps1'], ['if-no-files-found: error'], ...outputs.map(path => ['            ' + path]),
    ...['${{ inputs.apo_source_sha256 }}', '${{ github.event.inputs.apo_source_sha256 }}',
      '(Get-FileHash EqualizerAPO-1.4.2-source.zip).Hash'].map(value =>
      ['          Write-Host', '          $env:APO_SOURCE_SHA256 = ' + value + '\n          Write-Host']),
  ]) {
    if (!verifyWorkflow(workflow.replace(marker, () => replacement))) fail('Accepted workflow mutation ' + marker)
  }
}
console.log('Bundle packaging checks passed')
