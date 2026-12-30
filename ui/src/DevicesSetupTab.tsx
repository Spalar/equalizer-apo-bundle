import {useState} from 'react'
import {isWizardActiveError, modes, recovery, type ApplyWrite, type Device} from './api'

const options = {
  install_pre_mix:'Pre-mix: Install APO', use_original_pre_mix:'Pre-mix: Use original APO',
  install_post_mix:'Post-mix: Install APO', use_original_post_mix:'Post-mix: Use original APO',
  allow_silent_buffer_modification:'Allow silent buffer modification',
}

type Props = {
  commit:(change:ApplyWrite)=>Promise<{devices:Device[]}>
  devices: Device[], selected?:Device, choose:(id:string)=>void, wizard:()=>void,
  finish:(message:string,error:boolean,resumeReason?:string)=>void, locked:boolean
}
export default function DevicesSetupTab({commit,devices,selected,choose,wizard,finish,locked}:Props) {
  const [flow,setFlow] = useState(selected?.flow ?? 'Playback')
  const [draft,setDraft] = useState<Device>()
  const [busy,setBusy] = useState(false)
  const [copy,setCopy] = useState('')
  const current = draft ?? selected
  function select(id:string) {
    choose(id)
    setDraft(undefined)
    setCopy('')
  }
  async function apply(attach:boolean) {
    if (!current) return
    setBusy(true)
    try {
      const {devices} = await commit({
        device_id:current.id,mode:current.mode,flags:current.flags,attach,
      })
      if(devices.find(d=>d.id===current.id)?.attached!==attach) throw new Error('APO verification failed.')
      setDraft(undefined)
      finish('Windows Audio restarted. '+(attach?modes[current.mode]+' · APO verified active.':'APO verified inactive.'),false)
    } catch(error) {
      if (isWizardActiveError(error)) finish(error.message,true,error.message)
      else finish(recovery(error),true)
    } finally {
      setBusy(false)
    }
  }
  const rows = devices.filter(d=>d.flow===flow)
  return <fieldset disabled={busy||locked}>
    <div className="row controls">
      <h2>Audio devices</h2>
      <div className="segments">
        {(['Playback','Capture'] as const).map(kind=><button key={kind} aria-pressed={flow===kind}
          onClick={()=>{setFlow(kind);select(devices.find(d=>d.flow===kind)?.id ?? '')}}>{kind}</button>)}
      </div>
      <button id="start-wizard" disabled={!selected||flow!=='Playback'} onClick={wizard}>Start Auto Wizard</button>
    </div>
    <div className="devices">
      <div className="device"><span>Connector</span><span>Device</span><span>Status</span></div>
      {rows.map(d=><label key={d.id} className="device">
        <span><input type="radio" name="device" checked={selected?.id===d.id} onChange={()=>select(d.id)}/>{d.name}</span>
        <span>{d.id}{d.is_default?' · Default':''}</span>
        <span>{d.attached?'Installed · '+modes[d.mode]:'Not installed'}</span>
      </label>)}
      {!rows.length&&<p>No audio devices found. Connect a {flow.toLowerCase()} device, then refresh.</p>}
    </div>
    {current && <>
      <div className="row controls">
        <label>APO mode <select value={current.mode}
          onChange={e=>setDraft({...current,mode:e.target.value as Device['mode']})}>
          {Object.entries(modes).map(([mode,name])=><option value={mode} key={mode}>Install as {name}</option>)}
        </select></label>
        <button onClick={async()=>{
          try {
            await navigator.clipboard.writeText('Device: '+current.name+' '+current.id)
            setCopy('Device command copied.')
          } catch { setCopy('Copy failed. Allow clipboard access and try again.') }
        }}>Copy device command</button>
        <span role="status">{copy}</span>
      </div>
      <details>
        <summary>Troubleshooting</summary>
        <div className="flags">{Object.entries(options).map(([key,name])=>
          <label key={key}><input type="checkbox" checked={current.flags[key]}
            onChange={e=>setDraft({...current,flags:{...current.flags,[key]:e.target.checked}})}/>{name}</label>)}</div>
      </details>
    </>}
    <div className="row actions">
      <button className="primary" disabled={!current} onClick={()=>apply(true)}>Apply &amp; Restart Audio</button>
      {selected?.attached&&<button onClick={()=>apply(false)}>Detach APO</button>}
      <span role="status">{busy?'Restarting Windows Audio…':''}</span>
    </div>
  </fieldset>
}
