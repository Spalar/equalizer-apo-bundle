import { useLayoutEffect, useRef, useState } from 'react'
import { type WizardWrite, modes, native, recovery, type Device, type Wizard } from './api'

/** Audible preview of the simulator's two logical endpoint plays. Native plays through IPC. */
async function preview(context:AudioContext, label:(text:string)=>void) {
  if (context.state === 'suspended') {
    await Promise.race([context.resume(), new Promise<void>(resolve=>setTimeout(resolve, 250))])
  }
  if (context.state !== 'running') throw new Error('Audio playback blocked until interaction.')
  for (const [name,level] of [['Original',.035],['Equalizer',.09]] as const) {
    label('Playing ' + name)
    const tone = context.createOscillator()
    const volume = context.createGain()
    const now = context.currentTime
    tone.frequency.value = 220
    volume.gain.setValueAtTime(0,now).linearRampToValueAtTime(level,now+.02)
      .setValueAtTime(level,now+.32).linearRampToValueAtTime(0,now+.35)
    tone.connect(volume).connect(context.destination)
    await new Promise<void>(resolve=>{
      tone.onended = ()=>resolve()
      tone.start()
      tone.stop(now+.45)
    })
  }
}

type Props = {
  commit:(change:WizardWrite|'wizard-read')=>Promise<Wizard|null>
  resume?:Wizard
  reason?:string
  device:Device
  finish:(message:string,error:boolean,resumeReason?:string)=>void
}
export default function AutoWizardModal({commit,resume,reason,device,finish}:Props) {
  const dialog = useRef<HTMLDialogElement>(null)
  const audio = useRef<AudioContext | null>(null)
  const [round,setRound] = useState<Wizard | undefined>(resume)
  const [busy,setBusy] = useState(true)
  const [playing,setPlaying] = useState('')
  const [failure,setFailure] = useState('')
  const [heard,setHeard] = useState(false)
  const [canReplay,setCanReplay] = useState(false)
  const closing = useRef(false)

  useLayoutEffect(()=>{
    const modal = dialog.current!
    modal.showModal()
    if (resume) {
      setBusy(false)
      setCanReplay(!native && resume.phase==='eq' && !resume.error)
      setFailure(reason || resume.error || (native ? 'Setup was interrupted. Cancel and start again.' : 'Setup was interrupted. Replay the comparison or cancel to restore your settings.'))
    } else void run('start')
    return ()=>{ modal.close(); void audio.current?.close() }
  },[])

  async function play() {
    setHeard(false)
    setFailure('')
    try {
      if (!native) {
        audio.current ??= new AudioContext()
        await preview(audio.current,setPlaying)
      }
      setHeard(true)
    } catch {
      setFailure('The test sound could not play. Check your audio output and retry or cancel setup.')
    } finally {
      setPlaying('')
    }
  }

  async function run(action:string) {
    setCanReplay(false)
    setBusy(true)
    setFailure('')
    setHeard(false)
    try {
      const session = await commit({action,device_id:device.id,round})
      if (!session) {
        const message = 'Setup changed in another window. Review the current settings before continuing.'
        return finish(message,true,message)
      }
      if (session.device_id!==device.id) throw new Error('The playback device changed.')
      if (session.phase==='saved') return finish(modes[session.mode]+' saved. APO verified active.',false)
      if (session.phase==='restored') return finish('Setup cancelled. Previous audio settings were restored.',true)
      if (session.phase==='failed') return finish((session.error || 'All modes failed.')+' Try a mode in Devices & Setup.',true)
      if (session.phase!=='eq' || session.error) throw new Error(session.error || 'Playback failed.')
      setRound(session)
      setCanReplay(true)
      setBusy(false)
      await play()
    } catch(error) {
      const live = await commit('wizard-read').catch(()=>null)
      if (live?.restore_pending) setRound(live)
      else if (action!=='cancel') setRound(undefined)
      setFailure(recovery(error))
    } finally {
      setBusy(false)
    }
  }

  async function cancel() {
    if (busy || closing.current) return
    closing.current = true
    if (round) await run('cancel')
    else finish(failure,true)
    closing.current = false
  }

  return <dialog ref={dialog} aria-modal="true" aria-labelledby="wizard-title"
    onKeyDown={e=>{
      if(e.key!=='Tab') return
      const buttons = e.currentTarget.querySelectorAll<HTMLButtonElement>('button:enabled')
      const first = buttons[0], last = buttons[buttons.length-1]
      if(document.activeElement===(e.shiftKey?first:last)) {
        e.preventDefault()
        ;(e.shiftKey?last:first).focus()
      }
    }}
    onCancel={e=>{e.preventDefault(); void cancel()}}>
    <h2 id="wizard-title">Auto Wizard</h2>
    <p>{device.name} · {device.id}</p>
    <div className="steps" role="group" aria-label="Install modes">
      {Object.entries(modes).map(([key,name],i)=><span key={key}
        aria-current={round?.mode===key?'step':undefined}>{i+1} · {name}</span>)}
    </div>
    <p aria-live="polite">{busy?'Restarting Windows Audio…':playing || (heard?'Did you hear the equalizer?':'Playback unavailable')}</p>
    {failure && <p role="alert">{failure}</p>}
    {canReplay && !native && <button onClick={play} disabled={busy||!!playing}>Replay original and equalizer</button>}
    <div className="row actions">
      <button disabled={busy||!heard} className="primary" onClick={()=>run('confirm_heard')}>Yes, I hear it</button>
      <button disabled={busy||!heard} onClick={()=>run('report_not_heard')}>No, try next mode</button>
      <button autoFocus aria-disabled={busy} onClick={cancel}>Cancel</button>
    </div>
  </dialog>
}
