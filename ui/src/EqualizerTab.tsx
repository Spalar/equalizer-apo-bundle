import { useState } from 'react'
import { frequencies, type Band, type Eq, type EqEdit } from './api'


const layouts = {Band15:'15-band', Band31:'31-band', Variable:'Variable'}
const db = (n:number) => n.toLocaleString(undefined,{signDisplay:'exceptZero',maximumFractionDigits:1})
const hz = (n:number) => n >= 1000 ? (n/1000).toLocaleString() + 'k' : n.toLocaleString()

function curve(eq:Eq) {
  const points = eq.bands.map(({freq,gain}) => ({freq,gain:eq.enabled ? gain + eq.preamp : 0}))
  return points.sort((a,b) => a.freq - b.freq)
}

function Response({eq}:{eq:Eq}) {
  const points = curve(eq)
  const peak = Math.max(...points.map(p=>p.gain))
  const limit = Math.max(12,...points.map(p=>Math.ceil(Math.abs(p.gain)/6)*6))
  const x = (freq:number) => Math.log10(freq/20)*300
  const y = (gain:number) => 70 - gain*66/limit
  const line = [{...points[0],freq:20},...points,{...points.at(-1)!,freq:20000}]
    .map(p=>x(p.freq)+','+y(p.gain)).join(' ')
  return <section className="response">
    <div className="row"><h2>Frequency response</h2><span>Peak {db(peak)} dB</span></div>
    <div className="graph">
      <div className="scale"><span>{db(limit)}</span><span>0 dB</span><span>{db(-limit)}</span></div>
      <svg role="img" aria-label={`Frequency response, ${layouts[eq.mode]}, peak ${db(peak)} dB`}
        viewBox="0 0 900 140" preserveAspectRatio="none">
        {[4,37,70,103,136].map(v=><line key={v} x1="0" x2="900" y1={v} y2={v}/>)}
        {frequencies.map(f=><line key={f} x1={x(f)} x2={x(f)} y1="4" y2="136"/>)}
        <polygon points={'0,140 '+line+' 900,140'}/>
        <polyline points={line} vectorEffect="non-scaling-stroke"/>
      </svg>
      <div className="axis">{[20,63,200,630,2000,6300,20000].map(f=><span key={f}>{hz(f)}</span>)}</div>
    </div>
  </section>
}

/** Commit complete numbers on blur so a leading minus or decimal survives editing. */
function NumberField({label,value,commit,frequency=false}:{label:string,value:number,commit:(n:number)=>void,frequency?:boolean}) {
  const [draft,setDraft] = useState<string>()
  return <input type="number" aria-label={label} step="any" min={frequency?20:-30} max={frequency?20000:30}
    value={draft ?? value} onChange={e=>setDraft(e.target.value)}
    onKeyDown={e=>{if(e.key==='Enter') e.currentTarget.blur()}}
    onBlur={e=>{
      const n = e.target.valueAsNumber
      setDraft(undefined)
      if (!Number.isFinite(n)) {
        e.target.setCustomValidity('Enter a number and try again.')
        e.target.reportValidity()
        e.target.setCustomValidity('')
        return
      }
      const next = Math.max(+e.target.min,Math.min(+e.target.max,Math.round(n*10)/10))
      if (next!==value) commit(next)
    }}/>
}

export default function EqualizerTab({eq,save}:{eq:Eq,save:(edit:EqEdit)=>void}) {
  const band = (index:number,change:Partial<Band>)=>save({index,change,layout:eq.mode})
  const range = {type:'range',min:-30,max:30,step:.5}
  return <>
    <Response eq={eq}/>
    <div className="preamp">
      <label htmlFor="preamp">Preamp</label>
      <input {...range} id="preamp" value={eq.preamp} onChange={e=>save({preamp:+e.target.value})}/>
      <NumberField label="Preamp dB" value={eq.preamp} commit={preamp=>save({preamp})}/> dB
    </div>
    <section>
      <div className="row controls">
        <h2>Graphic EQ</h2>
        <div className="segments" role="group" aria-label="Band layout">
          {(Object.keys(layouts) as Eq['mode'][]).map(mode=><button key={mode} aria-pressed={eq.mode===mode}
            onClick={()=>save({mode})}>{layouts[mode]}</button>)}
        </div>
        <label>Preset <select value={eq.preset_name} onChange={e=>save({preset_name:e.target.value})}>
          <option value="flat">Flat</option><option>Bass Boost</option>
          {!['flat','Bass Boost'].includes(eq.preset_name)&&<option disabled value={eq.preset_name}>Custom</option>}
        </select></label>
      </div>
      <div className="bands" role="group" aria-label="Band gains in dB">
        {eq.bands.map(({freq,gain},i)=><div className="band" key={i}>
          <NumberField label={`Band ${i+1} gain dB`} value={gain} commit={gain=>band(i,{gain})}/>
          <input {...range} aria-label={freq+' Hz'} aria-orientation="vertical" aria-valuetext={db(gain)+' dB'}
            value={gain} onChange={e=>band(i,{gain:+e.target.value})}/>
          {eq.mode==='Variable' ? <NumberField frequency label={`Band ${i+1} frequency Hz`} value={freq}
            commit={freq=>band(i,{freq})}/> : hz(freq)}
        </div>)}
      </div>
    </section>
  </>
}
