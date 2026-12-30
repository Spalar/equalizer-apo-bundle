import {useEffect, useRef, useState} from 'react'
import {api, native, recovery, editEq, writeSettings, trialOpen, isWizardActiveError, type ApplyWrite, type SettingsWrite, type WizardWrite, type EqEdit, type EqWrite, type Wizard, type Device, type Eq, type Installer, type Tray} from './api'
import EqualizerTab from './EqualizerTab'
import DevicesSetupTab from './DevicesSetupTab'
import AutoWizardModal from './AutoWizardModal'

function Install({launch}:{launch:()=>void}) {
  const [state,setState] = useState<Installer>()
  const [busy,setBusy] = useState(false)
  const [error,setError] = useState('')
  async function action(step:'start'|'status'|'reset'|'launch') {
    setBusy(true)
    setError('')
    try {
      const result = await api<Installer>(`installer/${step}`,step==='status'?undefined:{})
      setState(result)
      if (result.launched && step==='launch' && !native) launch()
    } catch(e) { setError(recovery(e)) }
    finally { setBusy(false) }
  }
  useEffect(()=>{void action('status')},[])
  return <main className="install">
    <h1>EQ APO</h1>
    <h2>Equalizer APO 1.4.2</h2>
    <ul><li>System-wide equalizer</li><li>Restart Windows Audio without a PC reboot</li><li>Guided Auto Wizard</li></ul>
    <p>Equalizer APO is a separate GPL-2.0 program. This installer runs its unmodified setup with /S. EQ APO is licensed under MIT.</p>
    {state?.present&&<p>Equalizer APO is installed.</p>}
    <progress aria-label="Installation progress" max="100" value={busy?undefined:state?.progress}/>
    <p role="status">{busy?'Checking installation…':state?.stage}</p>
    {(error||state?.error)&&<p role="alert">{error||state?.error}</p>}
    <div className="row">
      {state?.stage==='complete'?<button className="primary" disabled={busy} onClick={()=>action('launch')}>Launch App &amp; Auto Wizard</button>:
        <button className="primary" disabled={busy} onClick={()=>action(state?'start':'status')}>{state?'Install':'Check installation'}</button>}
      {state?.error&&<button disabled={busy} onClick={()=>action('reset')}>Reset</button>}
    </div>
  </main>
}

type WorkerPending = {resolve:(value:unknown)=>void, reject:(error:Error)=>void}
let sharedWorker:SharedWorker|null = null
let nextWorkerId = 0
const workerPending = new Map<number,WorkerPending>()
const heldWorkerLocks = new Set<number>()

function getWorker() {
  if (sharedWorker) return sharedWorker
  const worker = new SharedWorker(new URL('./eq-worker.ts',import.meta.url),{type:'module'})
  worker.onerror = ()=>{
    sharedWorker = null
    const error = new Error('Could not start the equalizer. Reload and try again.')
    for (const entry of workerPending.values()) entry.reject(error)
    workerPending.clear()
  }
  worker.port.onmessage = ({data})=>{
    const entry = workerPending.get(data?.id)
    if (!entry) return
    workerPending.delete(data.id)
    if (data.failure) entry.reject(Object.assign(new Error(data.failure), data.code ? {code:data.code} : {}))
    else entry.resolve(data.granted ? true : data.value)
  }
  window.addEventListener('pagehide', ()=>{
    for (const id of heldWorkerLocks) worker.port.postMessage({id, kind:'unlock'})
    heldWorkerLocks.clear()
  }, {once:true})
  sharedWorker = worker
  return worker
}

function commit(change:EqWrite):Promise<Eq>
function commit(change:ApplyWrite):Promise<{devices:Device[]}>
function commit(change:WizardWrite|'wizard-read'):Promise<Wizard|null>
async function commit(change:SettingsWrite):Promise<Eq|{devices:Device[]}|Wizard|null> {
  if (navigator.locks) return navigator.locks.request('eq-apo-settings',()=>writeSettings(change))
  if (native) return writeSettings(change)
  // Plain HTTP lacks Web Locks. All simulator tabs share the same worker queue.
  const worker = getWorker()
  const id = ++nextWorkerId
  if (typeof change==='object' && !Array.isArray(change) && 'attach' in change) {
    await new Promise((resolve,reject)=>{
      workerPending.set(id,{resolve:resolve as (value:unknown)=>void,reject})
      worker.port.postMessage({id,kind:'lock'})
    })
    heldWorkerLocks.add(id)
    try { return await writeSettings(change) }
    finally {
      heldWorkerLocks.delete(id)
      worker.port.postMessage({id,kind:'unlock'})
    }
  }
  return new Promise((resolve,reject)=>{
    workerPending.set(id,{resolve:resolve as (value:unknown)=>void,reject})
    worker.port.postMessage({id,change})
  })
}

const tabs = ['Equalizer','Devices & Setup']
export default function App() {
  const [installer,setInstaller] = useState(location.pathname==='/installer'||new URLSearchParams(location.search).get('mode')==='installer')
  const autoStartWizard = useRef(new URLSearchParams(location.search).get('wizard')==='1')
  const [eq,setEq] = useState<Eq>()
  const [tray,setTray] = useState<Tray>()
  const [devices,setDevices] = useState<Device[]>([])
  const [id,setId] = useState('')
  const [tab,setTab] = useState(0)
  const [wizard,setWizard] = useState<Wizard|'start'|null>(null)
  const [wizardReason,setWizardReason] = useState('')
  const [setupRevision,setSetupRevision] = useState(0)
  const [switching,setSwitching] = useState(false)
  const [hidden,setHidden] = useState(false)
  const [saving,setSaving] = useState(false)
  const [notice,setNotice] = useState({message:'',error:false})
  const [trayError,setTrayError] = useState("")
  const popover = useRef<HTMLDialogElement>(null)
  const trayTrigger = useRef<HTMLButtonElement>(null)
  const saved = useRef<Eq|null>(null)
  const pending = useRef<EqEdit[]>([])
  const busy = useRef(false)
  const writing = saving || switching
  const selected = devices.find(d=>d.id===id)
  const playback = devices.filter(d=>d.flow==='Playback')
  const output = selected?.flow==='Playback'?selected:playback[0]

  useEffect(()=>{
    if (installer || !autoStartWizard.current) return
    const url = new URL(location.href)
    url.searchParams.delete('wizard')
    history.replaceState(null,'',url.pathname + url.search + url.hash)
  },[installer])

  async function load(resumeReason = '') {
    try {
      const [config,bar,list,session] = await Promise.all([
        api<Eq>('eq'),api<Tray>('tray'),api<{devices:Device[]}>('devices'),commit('wizard-read')
      ])
      const pendingWizard = trialOpen(session)
      const defaultOutput = list.devices.find(d=>d.flow==='Playback' && d.is_default)
      const firstPlayback = defaultOutput ?? list.devices.find(d=>d.flow==='Playback')
      const launchWizard = autoStartWizard.current
      autoStartWizard.current = false
      if (pendingWizard) {
        if (!list.devices.some(d=>d.id===session.device_id && d.flow==='Playback')) {
          throw new Error('The wizard playback device was removed. Reconnect it and reload.')
        }
        setTab(1)
        setWizardReason(resumeReason)
        setWizard(session)
      } else if (launchWizard && firstPlayback && bar.session_alive) {
        setTab(1)
        setWizardReason('')
        setWizard('start')
      }
      saved.current = config
      setEq(config)
      setTray(bar)
      setDevices(list.devices)
      setId(old=>pendingWizard ? session.device_id
        : launchWizard && firstPlayback ? firstPlayback.id
        : list.devices.some(d=>d.id===old) ? old : firstPlayback?.id ?? list.devices[0]?.id ?? '')
    } catch(error) { setNotice({message:recovery(error),error:true}) }
  }
  useEffect(()=>{if(!installer) void load()},[installer])

  /** Keep just the latest drag position while the previous atomic write finishes. */
  async function save(edit:EqEdit) {
    setEq(current=>current&&editEq(current,edit))
    setNotice({message:'',error:false})
    const queued = pending.current
    const last = queued.at(-1)
    if (last && (('preamp' in edit && 'preamp' in last) ||
      ('index' in edit && 'index' in last && edit.index===last.index && 'gain' in edit.change && 'gain' in last.change))) queued.pop()
    queued.push(edit)
    if (busy.current) return
    busy.current = true
    setSaving(true)
    try {
      while(pending.current.length) {
        const next = pending.current
        pending.current = []
        saved.current = await commit(next)
      }
      setEq(saved.current!)
    } catch(error) {
      pending.current = []
      setEq(saved.current!)
      if (isWizardActiveError(error)) {
        setNotice({message:error.message,error:true})
        void load(error.message)
      } else {
        setNotice({message:'The equalizer could not be saved. Reload and try again.',error:true})
      }
    } finally { busy.current = false; setSaving(false) }
  }

  async function bypass() {
    if (!eq || writing || busy.current) return
    busy.current = true
    setSwitching(true)
    setTrayError('')
    try {
      saved.current = await commit('bypass')
      setEq(saved.current)
      setNotice({message:'',error:false})
    } catch(error) {
      if (isWizardActiveError(error)) {
        if (popover.current?.open) { popover.current.close(); setHidden(false) }
        setNotice({message:error.message,error:true})
        void load(error.message)
      } else if (popover.current?.open) setTrayError(recovery(error))
      else setNotice({message:recovery(error),error:true})
    } finally { busy.current = false; setSwitching(false) }
  }

  async function trayAction(change:Pick<Tray,'launch_at_startup'>|'exit') {
    if (writing || busy.current) return
    setSaving(true)
    setTrayError("")
    try {
      const bar = await (change==='exit'?api<Tray>('tray/exit',{}):api<Tray>('tray',change))
      setTray(bar)
      setNotice({message:'',error:false})
    } catch(error) { setTrayError(recovery(error)) }
    finally { setSaving(false) }
  }

  useEffect(()=>{
    if (setupRevision) document.getElementById("start-wizard")?.focus()
  },[setupRevision])

  function finish(message:string,error:boolean,resumeReason = '') {
    if (wizard) setSetupRevision(v=>v+1)
    setWizard(null)
    setWizardReason('')
    setNotice({message,error})
    void load(resumeReason)
  }
  function switchTab(index:number) {
    setTab(index)
    document.getElementById('tab'+index)?.focus()
  }
  function startWizard() {
    if(!output||writing) return
    setId(output.id)
    setTab(1)
    setNotice({message:'',error:false})
    setWizardReason('')
    setWizard('start')
  }
  useEffect(()=>{
    function shortcut(e:KeyboardEvent) {
      if (!e.ctrlKey || !eq || hidden || wizard || popover.current?.open || !tray?.session_alive) return
      if (e.key==='1'||e.key==='2') switchTab(+e.key-1)
      else if (e.key.toLowerCase()==='b') void bypass()
      else if (e.shiftKey&&e.key.toLowerCase()==='w') startWizard()
      else return
      e.preventDefault()
    }
    document.addEventListener('keydown',shortcut)
    return ()=>document.removeEventListener('keydown',shortcut)
  })

  if(installer) return <Install launch={()=>{
    history.replaceState(null,'','/')
    setInstaller(false);setTab(1);setWizard('start')
  }}/>
  if(!eq||!tray) return <main aria-busy={!notice.error}>{notice.error?
    <p role="alert">{notice.message} <button onClick={()=>void load()}>Retry</button></p>:<div className="skeleton">Loading audio settings…</div>}</main>
  if(!tray.session_alive) return <main><h1>EQ APO</h1><p role="status">Session ended.</p></main>
  const status = !eq.enabled?'Bypassed':output?.attached?'Processing on':'Not installed'
  const alert = notice.message&&<p role={notice.error?'alert':'status'}>{notice.message}</p>
  return <>
    <header>
      <h1><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M2 9v6m5-11v16m5-18v20m5-16v12m5-9v6"/></svg>EQ APO</h1>
      {!hidden&&<button onClick={()=>{setHidden(true);popover.current?.showModal()}}>Minimize</button>}
      <button ref={trayTrigger} onClick={()=>popover.current?.showModal()}>Tray</button>
    </header>
    {!hidden&&<>
      <nav aria-label="Audio settings"><div role="tablist" aria-label="EQ APO">
        {tabs.map((name,i)=><button key={name} role="tab" id={'tab'+i} aria-selected={tab===i}
          aria-controls={'panel'+i} tabIndex={tab===i?0:-1} onClick={()=>setTab(i)}
          onKeyDown={e=>{if(['ArrowLeft','ArrowRight'].includes(e.key)) switchTab(1-i)}}>{name}</button>)}
      </div></nav>
      <main>
        {alert}
        <div role="tabpanel" id="panel0" aria-labelledby="tab0" hidden={tab!==0}>
          {!output?<p>No playback device is available. Connect a device, then open <button onClick={()=>switchTab(1)}>Devices &amp; Setup</button>.</p>:<>
            <div className="row toolbar">
              <select aria-label="Playback device" value={output.id} onChange={e=>setId(e.target.value)}>
                {playback.map(d=><option key={d.id} value={d.id}>{d.name} · {d.id}</option>)}
              </select>
              <span>{status}</span>
              <span role="status">{writing?'Saving…':notice.error?'':`Saved · ${eq.write_ms} ms`}</span>
              <button role="switch" aria-checked={eq.enabled} disabled={writing} onClick={bypass}>
                {eq.enabled?'Equalizer on':'Bypassed'}
              </button>
            </div>
            <fieldset disabled={switching}><EqualizerTab eq={eq} save={save}/></fieldset>
          </>}
        </div>
        <div role="tabpanel" id="panel1" aria-labelledby="tab1" hidden={tab!==1}>
          {tab===1&&<DevicesSetupTab key={setupRevision} commit={commit} devices={devices} selected={selected} choose={setId}
            wizard={startWizard} finish={finish} locked={writing}/>}
        </div>
      </main>
    </>}
    <dialog ref={popover} className="tray" aria-modal="true" aria-label="EQ APO tray"
      onClose={()=>{if (!document.activeElement || document.activeElement===document.body) trayTrigger.current?.focus()}}
      onKeyDown={e=>{
        if (e.key!=='Tab') return
        const controls = e.currentTarget.querySelectorAll<HTMLElement>('button:not(:disabled),input:not(:disabled)')
        const first = controls[0], last = controls[controls.length-1]
        if (first && last && document.activeElement===(e.shiftKey?first:last)) {
          e.preventDefault()
          ;(e.shiftKey?last:first).focus()
        }
      }}>
      <h2>{status}</h2>
      {trayError&&<p role="alert">{trayError}</p>}
      <button className="primary" aria-pressed={!eq.enabled} aria-disabled={writing} onClick={bypass}>Bypass</button>
      <button onClick={()=>{setHidden(false);popover.current?.close();trayTrigger.current?.focus()}}>Open</button>
      <label><input type="checkbox" aria-disabled={writing} checked={tray.launch_at_startup}
        onChange={e=>trayAction({launch_at_startup:e.target.checked})}/>Launch at startup</label>
      <button aria-disabled={writing} onClick={()=>trayAction('exit')}>Exit</button>
    </dialog>
    {wizard&&output&&<AutoWizardModal
      key={wizard==='start'?'start':(wizard.token ?? `${wizard.device_id}:${wizard.mode}`)}
      commit={commit}
      resume={wizard==='start'?undefined:wizard}
      reason={wizardReason||undefined}
      device={wizard==='start'?output:(devices.find(d=>d.id===wizard.device_id)??output)}
      finish={finish}/>}
  </>
}
