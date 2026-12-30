import {useEffect, useRef, useState} from 'react'
import {api, native, recovery, type Installer} from './api'

const highlights = [
  {title:'System-wide equalizer', detail:'Process playback on the devices you choose.'},
  {title:'Restart without reboot', detail:'Restarts Windows Audio without a PC reboot.'},
  {title:'Guided Auto Wizard', detail:'Hear original and equalizer, then keep or roll back.'},
]
const steps = [
  {id:'check', label:'Check package', stage:'verifying'},
  {id:'apo', label:'Install Equalizer APO', stage:'installing_apo'},
  {id:'app', label:'Install EQ APO', stage:'installing_app'},
  {id:'finish', label:'Finish', stage:'finishing'},
]
const stageText: Record<string,string> = {
  idle:'Ready to install.',
  ready:'Ready to install.',
  present:'Setup will skip /S.',
  verifying:'Checking the package.',
  installing_apo:'Installing Equalizer APO.',
  installing_app:'Installing EQ APO.',
  finishing:'Finishing installation.',
  complete:'Install finished.',
  error:'Installation stopped.',
  aborted:'Installation aborted.',
}

type Operation = 'start'|'status'|'reset'|'launch'

function shownError(error:string) {
  if (/SHA-256|checksum/i.test(error)) return error + '. Get a new copy of the installer and try again.'
  if (/Setup exited/i.test(error)) return error + '. Check installed apps before retrying. Setup may have made changes.'
  return error
}

export default function InstallerView({launch}:{launch:()=>void}) {
  const [state,setState] = useState<Installer>()
  const [busy,setBusy] = useState<Operation>()
  const [failure,setFailure] = useState<{operation:Operation,message:string}>()
  const [panel,setPanel] = useState(0)
  const [skipApo,setSkipApo] = useState(false)
  const [active,setActive] = useState(-1)
  const [floor,setFloor] = useState(0)
  const generation = useRef(0)

  function remember(result:Installer) {
    setState(result)
    if (['idle','ready','present','aborted'].includes(result.stage)) setFloor(0)
    else if (result.stage!=='complete') setFloor(current=>Math.max(current,result.progress||0))
    if (['idle','ready','present','installing_app','installing_apo'].includes(result.stage))
      setSkipApo(result.stage==='present' || result.present)
  }

  async function action(operation:Operation, retry=false) {
    const id = ++generation.current
    setBusy(operation)
    setFailure(undefined)
    let polling = operation==='start'
    async function poll() {
      if (!polling || generation.current!==id) return
      try {
        const update = await api<Installer>('installer/status')
        if (polling && generation.current===id && steps.some(step=>step.stage===update.stage))
          remember(update)
      } catch {
        // The pending start request still returns the authoritative result.
      }
      if (polling && generation.current===id) window.setTimeout(poll,150)
    }
    try {
      if (operation==='start') {
        setFloor(0)
        if (retry) {
          const reset = await api<Installer>('installer/reset',{})
          if (generation.current!==id) return
          remember(reset)
        }
        setActive(0)
        window.setTimeout(poll,150)
      }
      const result = await api<Installer>(`installer/${operation}`,operation==='status'?undefined:{})
      if (generation.current!==id) return
      if (operation==='reset') setFloor(0)
      if (!native && operation==='status' && result.launched)
        remember({...result,stage:'present',progress:0})
      else remember(result)
      if (operation==='launch' && result.launched && !native) launch()
    } catch(e) {
      if (generation.current===id) setFailure({operation,message:recovery(e)})
    } finally {
      polling = false
      if (generation.current===id) setBusy(undefined)
    }
  }
  useEffect(()=>{
    void action('status')
    return ()=>{generation.current++}
  },[])

  // Fast workers can finish between polls. Show only steps confirmed by the worker.
  const complete = state?.stage==='complete'
  const target = complete ? steps.length : steps.findIndex(step=>step.stage===state?.stage)
  const reduced = matchMedia('(prefers-reduced-motion: reduce)').matches
  useEffect(()=>{
    if (busy==='start' && target<0) return
    if (active===target) return
    if (active<0 || target<active || reduced) return setActive(target)
    const next = active===0 && skipApo ? 2 : active+1
    const timer = window.setTimeout(()=>setActive(next),250)
    return ()=>clearTimeout(timer)
  },[target,active,skipApo,busy,reduced])

  const failed = failure?.message || state?.error
  const retry = failure?.operation ?? 'start'
  const done = complete && active===steps.length
  const playing = complete && !done
  const stage = playing || busy==='start' ? steps[active]?.stage : state?.stage
  const highlight = highlights[panel]
  return <main className="install">
    <h1>EQ APO</h1>
    <p>Version 1.0 · Windows 64-bit</p>
    <h2>What this installs</h2>
    <section aria-label="Highlights">
      <ul>
        {highlights.map((item,i)=><li key={item.title} aria-current={i===panel?'true':undefined}>{item.title}</li>)}
      </ul>
      <p>{highlight.detail}</p>
      <div className="row">
        <button type="button" disabled={!!busy} onClick={()=>setPanel(i=>(i+highlights.length-1)%highlights.length)}>Previous highlight</button>
        <button type="button" disabled={!!busy} onClick={()=>setPanel(i=>(i+1)%highlights.length)}>Next highlight</button>
      </div>
    </section>
    <p>Equalizer APO is a separate GPL-2.0 program. This installer runs the unmodified Equalizer APO 1.4.2 setup with /S. EQ APO itself is MIT.</p>
    <ol className="steps" aria-label="Install steps">
      {steps.map((step,index)=>{
        const value = step.id==='apo' && skipApo ? 'skipped'
          : index<active ? 'complete' : index===active ? 'active' : 'pending'
        return <li key={step.id} aria-current={value==='active'?'step':undefined}>
          {step.label} · {value}
        </li>
      })}
    </ol>
    <progress aria-label="Installation progress" max="100" value={playing ? Math.max(floor,Math.max(0,active)*25) : state?.progress??0}/>
    <p role="status">{stage ?? 'Checking installation…'}</p>
    <p className="install-message">
      {state?.present&&!playing&&<span>Equalizer APO is installed.</span>}{' '}
      {failure ? 'The request failed.' : stage ? stageText[stage] : 'Checking installation…'}
    </p>
    {failed&&<p role="alert">{shownError(failed)}</p>}
    <div className="row">
      {failed ? <>
        <button className="primary" disabled={!!busy} onClick={()=>action(retry,true)}>Retry</button>
        {retry==='start'&&<>
          <button disabled={!!busy} onClick={()=>action('reset')}>Abort</button>
          <button disabled={!!busy} onClick={()=>action('reset')}>Reset</button>
        </>}
      </> : done
        ? <button className="primary" disabled={!!busy || (native && state.launched)} onClick={()=>action('launch')}>Launch App &amp; Auto Wizard</button>
        : <button className="primary" disabled={!!busy||!state||playing} aria-busy={!!busy} onClick={()=>action('start')}>Install</button>}
      {busy==='start'&&!failed&&<button onClick={()=>action('reset')}>Abort</button>}
    </div>
  </main>
}
