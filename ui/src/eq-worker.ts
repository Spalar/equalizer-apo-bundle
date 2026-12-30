import {writeSettings} from './api'

// Complete each read and write together, even if its initiating tab closes.
let queue = Promise.resolve()
let nextPort = 0
const locks = new Map<string,()=>void>()

self.addEventListener('connect', event=>{
  const [port] = (event as MessageEvent).ports
  const portId = ++nextPort
  port.onmessage = ({data})=>{
    const {id, kind, change} = data
    const lockKey = `${portId}:${id}`
    if (kind === 'unlock') {
      locks.get(lockKey)?.()
      locks.delete(lockKey)
      return
    }
    if (kind === 'lock') {
      queue = queue.then(()=>new Promise<void>(resolve=>{
        const release = ()=>{ clearTimeout(timer); locks.delete(lockKey); resolve() }
        const timer = setTimeout(release, 15_000)
        locks.set(lockKey, release)
        port.postMessage({id, granted: true})
      }))
      return
    }
    queue = queue.then(async ()=>{
      try { port.postMessage({id, value: await writeSettings(change)}) }
      catch (error) {
        port.postMessage({
          id,
          failure: error instanceof Error ? error.message : 'Save failed.',
          code: error && typeof error === 'object' && 'code' in error ? error.code : undefined,
        })
      }
    })
  }
})
