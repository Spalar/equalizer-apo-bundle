import assert from 'node:assert/strict'
import { afterEach, describe, it } from 'node:test'
import { api, writeSettings, type Wizard } from './api.ts'

type InvokeCall = { command: string, args: object | undefined }
type InvokeFn = <T>(command: string, args?: object) => Promise<T>

const originalWindow = globalThis.window

function stubTauri(handler: (command: string, args?: object) => Promise<unknown> | unknown) {
  const calls: InvokeCall[] = []
  const invoke: InvokeFn = async <T,>(command: string, args?: object) => {
    calls.push({ command, args })
    return await handler(command, args) as T
  }
  Object.defineProperty(globalThis, 'window', {
    value: { __TAURI_INTERNALS__: { invoke } },
    configurable: true,
    writable: true,
  })
  return calls
}

afterEach(() => {
  if (originalWindow === undefined) {
    Reflect.deleteProperty(globalThis, 'window')
  } else {
    Object.defineProperty(globalThis, 'window', {
      value: originalWindow,
      configurable: true,
      writable: true,
    })
  }
})

describe('native Tauri ui_ipc transport', () => {
  it('routes every native API call through ui_ipc with {method, path, body?} and unwraps 2xx envelopes', async () => {
    const calls = stubTauri((_command, args) => {
      const req = args as { path?: string }
      if (req?.path === '/api/wizard') return { status: 200, body: null }
      return { status: 200, body: { ok: true, echoed: req?.path } }
    })

    const eqRes = await api<{ ok: boolean, echoed: string }>('eq')
    assert.deepEqual(eqRes, { ok: true, echoed: '/api/eq' })

    const putEqBody = { enabled: true, preamp: -2, mode: 'Band15', bands: [], preset_name: 'flat' }
    await api('eq', putEqBody)
    await api('devices')
    const applyBody = { device_id: 'AI-01', mode: 'LfxGfx', flags: {}, attach: true }
    await api('apply', applyBody)
    const wizardRes = await api<Wizard | null>('wizard')
    assert.equal(wizardRes, null)
    const wizardStart = { action: 'start', device_id: 'AI-01' }
    await api('wizard', wizardStart)
    await api('tray')
    await api('tray', { bypass: true })
    await api('tray/exit', {})
    await api('installer/status')
    await api('installer/start', {})
    await api('installer/launch', {})
    await api('installer/reset', {})

    assert.deepEqual(calls, [
      { command: 'ui_ipc', args: { method: 'GET', path: '/api/eq' } },
      { command: 'ui_ipc', args: { method: 'PUT', path: '/api/eq', body: putEqBody } },
      { command: 'ui_ipc', args: { method: 'GET', path: '/api/devices' } },
      { command: 'ui_ipc', args: { method: 'POST', path: '/api/apply', body: applyBody } },
      { command: 'ui_ipc', args: { method: 'GET', path: '/api/wizard' } },
      { command: 'ui_ipc', args: { method: 'POST', path: '/api/wizard', body: wizardStart } },
      { command: 'ui_ipc', args: { method: 'GET', path: '/api/tray' } },
      { command: 'ui_ipc', args: { method: 'PUT', path: '/api/tray', body: { bypass: true } } },
      { command: 'ui_ipc', args: { method: 'POST', path: '/api/tray/exit', body: {} } },
      { command: 'ui_ipc', args: { method: 'GET', path: '/api/installer/status' } },
      { command: 'ui_ipc', args: { method: 'POST', path: '/api/installer/start', body: {} } },
      { command: 'ui_ipc', args: { method: 'POST', path: '/api/installer/launch', body: {} } },
      { command: 'ui_ipc', args: { method: 'POST', path: '/api/installer/reset', body: {} } },
    ])
    for (const call of calls) {
      if ((call.args as { method: string }).method === 'GET') {
        assert.equal('body' in (call.args as object), false)
      }
    }
  })

  it('throws the refusal message on 400, 409, and 500 ui_ipc envelopes', async () => {
    for (const [status, body, expected] of [
      [400, { error: 'Invalid device ID' }, /Invalid device ID/],
      [409, { error: 'Windows asked for permission and the request was cancelled.' }, /permission.*cancelled/],
      [500, {}, /Audio settings are unavailable\./],
    ] as const) {
      const calls = stubTauri(() => ({ status, body }))
      await assert.rejects(() => api('apply', { device_id: 'BAD', attach: true }), expected)
      assert.equal(calls.length, 1)
      assert.equal(calls[0].command, 'ui_ipc')
    }
  })
})

describe('writeSettings stale-round guard', () => {
  it('refuses confirm_heard when another window advanced mode within the same trial_id', async () => {
    let serverWizard: Wizard = {
      device_id: 'AI-04',
      mode: 'LfxGfx',
      phase: 'eq',
      error: null,
      trial_id: 7,
      restore_pending: false,
    }
    const calls = stubTauri((_command, args) => {
      const req = args as { method: string, path: string }
      if (req.method === 'GET' && req.path === '/api/wizard') {
        return { status: 200, body: serverWizard }
      }
      return { status: 200, body: { ...serverWizard, phase: 'saved' } }
    })

    const initialRound = await writeSettings('wizard-read') as Wizard
    assert.equal(initialRound.mode, 'LfxGfx')
    assert.equal(initialRound.trial_id, 7)

    // Another tab advances the same trial (trial_id unchanged) to SfxEfx.
    serverWizard = { ...serverWizard, mode: 'SfxEfx' }
    const postCountBefore = calls.filter(c => (c.args as { method: string }).method === 'POST').length

    const result = await writeSettings({
      action: 'confirm_heard',
      device_id: 'AI-04',
      round: initialRound,
    })

    assert.equal(result, null)
    const postCountAfter = calls.filter(c => (c.args as { method: string }).method === 'POST').length
    assert.equal(postCountAfter, postCountBefore)
  })
})
