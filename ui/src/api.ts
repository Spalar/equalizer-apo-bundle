export type Band = {freq: number, gain: number, q: number}
export type Eq = {
  enabled: boolean
  preamp: number
  mode: 'Band15' | 'Band31' | 'Variable'
  bands: Band[]
  preset_name: string
  write_ms: number
}
export const modes = {LfxGfx:'LFX/GFX', SfxEfx:'SFX/EFX', SfxMfx:'SFX/MFX'}
export type Device = {
  id: string
  name: string
  is_default: boolean
  flow: 'Playback' | 'Capture'
  attached: boolean
  mode: keyof typeof modes
  flags: Record<string,boolean>
}
export type Tray = {bypass:boolean, launch_at_startup:boolean, session_alive:boolean}
export type Wizard = {
  device_id:string
  mode:Device['mode']
  phase:string
  error:string|null
  trial_id?:string|number
  restore_pending?:boolean
  token?:string
}
export type Installer = {stage:string, progress:number, present:boolean, launched:boolean, error:string|null}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: {invoke<T>(command:string,args?:object): Promise<T>}
  }
}
export const native = typeof window==='undefined' ? undefined : window.__TAURI_INTERNALS__

/** Keep simulator fixtures out of the native command surface. */
export async function api<T>(route:'eq'|'devices'|'apply'|'wizard'|'tray'|'tray/exit'|`installer/${'status'|'start'|'launch'|'reset'}`, body?:object):Promise<T> {
  const method = !body ? 'GET' : route === 'eq' || route === 'tray' ? 'PUT' : 'POST'
  const bridge = typeof window === 'undefined' ? undefined : window.__TAURI_INTERNALS__
  if (bridge) {
    const args = body !== undefined ? {method, path: '/api/' + route, body} : {method, path: '/api/' + route}
    const response = await bridge.invoke<{status:number, body?:unknown}>('ui_ipc', args)
    if (!response || typeof response.status !== 'number' || response.status < 200 || response.status >= 300) {
      const message = response?.body && typeof response.body === 'object' && 'error' in response.body && typeof response.body.error === 'string'
        ? response.body.error
        : ''
      throw new Error(message || 'Audio settings are unavailable.')
    }
    return response.body as T
  }
  const response = await fetch('/api/' + route, {
    method, body: JSON.stringify(body), headers: body && {'Content-Type':'application/json'},
  })
  const data = await response.json()
  if (!response.ok) throw new Error(data.error || 'Audio settings are unavailable.')
  return data
}

export function recovery(error: unknown) {
  const message = error instanceof Error ? error.message : String(error)
  if (/permission|cancelled/i.test(message)) return message + ' Try again and accept the Windows prompt.'
  if (/locked/i.test(message)) return message + ' Close apps using audio and try again.'
  if (/removed|unknown device/i.test(message)) return message + ' Choose another playback device.'
  return message + ' Check your audio settings and try again.'
}

export const frequencies = [20,25,31.5,40,50,63,80,100,125,160,200,250,315,400,500,630,800,1000,1250,1600,2000,2500,3150,4000,5000,6300,8000,10000,12500,16000,20000]
export type EqEdit = {preamp:number} | {mode:Eq['mode']} | {preset_name:string}
  | {index:number, change:Partial<Band>, layout:Eq['mode']}
export type EqWrite = EqEdit[] | 'bypass'

/** Preview and persist the same field edits, even when another editor saved first. */
export function editEq(eq:Eq, edit:EqEdit):Eq {
  if ('preamp' in edit) return {...eq,...edit}
  if ('index' in edit) {
    if (eq.mode!==edit.layout || !eq.bands[edit.index]) throw new Error('Band layout changed. Reload and try again.')
    return {...eq,preset_name:'custom',bands:eq.bands.map((b,i)=>i===edit.index?{...b,...edit.change}:b)}
  }
  if ('preset_name' in edit) {
    return {...eq,...edit,preamp:0,bands:eq.bands.map(b=>({...b,
      gain:edit.preset_name==='Bass Boost' ? b.freq<=100?6:b.freq<=250?3:0 : 0}))}
  }
  if (edit.mode==='Variable') return {...eq,...edit}
  const centers = edit.mode==='Band31'?frequencies:frequencies.filter((_,i)=>i%2)
  const bands = centers.map(freq=>{
    const nearest = eq.bands.reduce((a,b)=>Math.abs(a.freq-freq)<=Math.abs(b.freq-freq)?a:b)
    return {...nearest,freq}
  })
  return {...eq,...edit,bands}
}

async function writeEq(change:EqWrite) {
  const latest = await api<Eq>('eq')
  if (change==='bypass') {
    await api<Tray>('tray',{bypass:latest.enabled})
    return api<Eq>('eq')
  }
  const {enabled,preamp,mode,bands,preset_name} = change.reduce(editEq,latest)
  return api<Eq>('eq',{enabled,preamp,mode,bands,preset_name})
}

export type ApplyWrite = {
  device_id:string
  mode:Device['mode']
  flags:Record<string,boolean>
  attach:boolean
}
export type WizardWrite = {action:string, device_id:string, round?:Wizard}
export type SettingsWrite = EqWrite | ApplyWrite | WizardWrite | 'wizard-read'

const WIZARD_ACTIVE_CODE = 'WIZARD_ACTIVE'
const GENERATION_KEY = 'eq-apo-wizard-generation'
let memoryGeneration = 0

export function isWizardActiveError(error:unknown): error is Error {
  return error instanceof Error && (error as {code?:string}).code === WIZARD_ACTIVE_CODE
}

function wizardActiveError() {
  return Object.assign(
    new Error('Auto Wizard is running. Finish or cancel setup before changing settings.'),
    {code: WIZARD_ACTIVE_CODE},
  )
}

function readGeneration():number {
  try {
    const stored = Number(globalThis.localStorage?.getItem(GENERATION_KEY) ?? '')
    if (Number.isFinite(stored) && stored > memoryGeneration) memoryGeneration = stored
  } catch { /* SharedWorker uses in-process memoryGeneration across tabs. */ }
  return memoryGeneration
}

function bumpGeneration():number {
  const next = readGeneration() + 1
  memoryGeneration = next
  try { globalThis.localStorage?.setItem(GENERATION_KEY, String(next)) } catch {}
  return next
}

function trialToken(session:Wizard):string {
  if (session.trial_id !== undefined && session.trial_id !== null) return `id:${session.trial_id}`
  return `gen:${readGeneration()}`
}

export function trialOpen(session:Wizard|null):session is Wizard {
  return !!session && (session.phase==='eq' || session.phase==='bypass' || !!session.restore_pending)
}

async function readLiveTrial():Promise<Wizard|null> {
  const session = await api<Wizard|null>('wizard')
  if (!session || !trialOpen(session)) return session
  return {...session, token: trialToken(session)}
}

export function activeTrial(session:Wizard|null):session is Wizard {
  return session?.phase==='eq' || session?.phase==='bypass'
}

function sameTrial(current:Wizard, round:Wizard|undefined) {
  if (!round?.token || current.token!==round.token) return false
  if ((current.trial_id ?? null) !== (round.trial_id ?? null)) return false
  return current.device_id===round.device_id && current.mode===round.mode && current.phase===round.phase
    && !!current.restore_pending===!!round.restore_pending
}

/** Read and act inside the same cross-tab lock. Null tells the caller to reload the trial. */
export async function writeSettings(change:SettingsWrite):Promise<Eq|{devices:Device[]}|Wizard|null> {
  if (change==='wizard-read') return readLiveTrial()
  if (change==='bypass' || Array.isArray(change)) {
    if (trialOpen(await api<Wizard|null>('wizard'))) throw wizardActiveError()
    return writeEq(change)
  }
  if ('attach' in change) {
    if (trialOpen(await api<Wizard|null>('wizard'))) throw wizardActiveError()
    return api<{devices:Device[]}>('apply',change)
  }
  const {action,device_id,round} = change
  const current = await readLiveTrial()
  if (action==='start') {
    if (trialOpen(current)) return null
    bumpGeneration()
  } else if (action==='cancel' && current?.restore_pending) {
    if (!sameTrial(current, round)) return null
  } else if (!activeTrial(current) || current.device_id!==device_id || !sameTrial(current, round)) return null
  const session = await api<Wizard>('wizard',{action,device_id})
  if (trialOpen(session)) return {...session, token: trialToken(session)}
  bumpGeneration()
  return session
}
