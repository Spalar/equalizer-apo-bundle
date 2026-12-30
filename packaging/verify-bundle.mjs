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
console.log('Bundle packaging checks passed')
