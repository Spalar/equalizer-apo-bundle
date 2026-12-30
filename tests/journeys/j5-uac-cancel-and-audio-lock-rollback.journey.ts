import { journey, expect, checkPage, reset, fault, snapshot, restored } from './support/journey';

journey('J5',['desktop','phone'],'Refused permission, lock and write failures preserve prior settings',async({page,request})=>{
  for(const name of ['uac_cancel','service_lock','all_modes_fail','write_failure']) {
    await reset(request,'prior');
    await page.goto('/');
    await page.getByRole('tab',{name:'Devices & Setup'}).click();
    await page.getByRole('radio',{name:/AI-04/}).check();
    const before = await snapshot(request);
    const prior = before.registry['AI-04'];
    expect(prior.owner).toBe('TrustedInstaller');
    expect(prior.acl).toBe('admin-write');
    expect(prior.values['{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},1']).toBe('{AAAAAAAA-AAAA-AAAA-AAAA-AAAAAAAAAAAA}');
    expect(prior.values['{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},2']).toBe('{BBBBBBBB-BBBB-BBBB-BBBB-BBBBBBBBBBBB}');
    expect(Object.values(prior.values)).toContain(null);
    expect(Object.values(prior.values).filter(v=>String(v).includes(';'))).toHaveLength(2);
    expect(before.config_bytes).toContain('Preamp: -4.0 dB');
    expect(before.config_bytes).toContain('Include: custom.txt');
    await fault(request,name);
    const alert = page.getByRole('alert');
    if(name==='write_failure') {
      await page.getByRole('tab',{name:'Equalizer'}).click();
      await page.getByRole('slider',{name:'Preamp'}).press('ArrowRight');
      await expect(alert).toContainText('could not be saved');
      await expect(page.getByRole('slider',{name:'Preamp'})).toHaveValue('-4');
    } else if(name==='all_modes_fail') {
      await page.getByRole('button',{name:'Start Auto Wizard'}).click();
      for(const mode of ['LFX/GFX','SFX/EFX','SFX/MFX']) {
        await expect(page.getByRole('dialog').getByText(new RegExp(mode))).toHaveAttribute('aria-current','step');
        await page.getByRole('button',{name:'No, try next mode'}).click();
      }
      await expect(alert).toContainText('Previous settings were restored');
    } else {
      await page.getByRole('combobox',{name:'APO mode'}).selectOption('SfxMfx');
      await page.getByRole('button',{name:'Apply & Restart Audio'}).click();
      await expect(alert).toContainText(name==='service_lock'?/locked after 3 retries.*restored.*Close apps/:/permission.*cancelled.*unchanged.*accept/);
    }
    await checkPage(page);
    const after = await snapshot(request);
    restored(before,after);
    // The three locked attempts precede one restart of the restored settings.
    if(name==='service_lock') expect(after.trace.filter((s:string)=>s==='restart AI-04')).toHaveLength(4);
    if(name==='uac_cancel') expect(after.trace.join(' ')).not.toContain('restart');
  }

  const install = page.getByRole('button',{name:'Install',exact:true});
  const status = page.getByRole('status');
  const launch = page.getByRole('button',{name:'Launch App & Auto Wizard'});
  for(const scenario of ['installer_failure','installer_present','fresh']) {
    await reset(request);
    if(scenario!=='fresh') await fault(request,scenario);
    await page.goto('/installer');
    await expect(status).toHaveText(scenario==='installer_present'?'present':'idle');
    await expect(page.getByRole('progressbar')).toHaveJSProperty('value',0);
    await expect(page.getByText('Equalizer APO is installed.')).toHaveCount(scenario==='installer_present'?1:0);
    await checkPage(page);
    await install.click();
    if(scenario==='installer_failure') {
      await expect(page.getByRole('alert')).toContainText('setup failed');
      await expect(launch).toHaveCount(0);
      await page.getByRole('button',{name:'Reset'}).click();
      await expect(status).toHaveText('idle');
      await expect(page.getByRole('alert')).toHaveCount(0);
      expect((await snapshot(request)).trace).toContain('installer reset');
      continue;
    }
    await expect(status).toHaveText('complete');
    await expect(page.getByRole('progressbar')).toHaveJSProperty('value',100);
    const state = await snapshot(request);
    expect(state.trace.filter((s:string)=>s.startsWith('installer '))).toEqual([
      scenario==='installer_present'?'installer skip /S':'installer /S'
    ]);
    await launch.click();
    await expect(page).toHaveURL('/');
    await expect(page.getByRole('dialog',{name:'Auto Wizard'})).toBeVisible();
    await expect(page.getByRole('button',{name:'Yes, I hear it'})).toBeEnabled();
    expect((await snapshot(request)).trace).toContain('installer launch');
    await checkPage(page);
    await page.getByRole('button',{name:'Cancel'}).click();
    await expect(page.getByRole('alert')).toContainText('restored');
    restored(state,await snapshot(request));
  }

  // Opening /?wizard=1 (as launched by eqapo-modern --wizard) clears the query string and starts Auto Wizard.
  const beforeQueryWizard = await reset(request);
  await page.goto('/?wizard=1');
  await expect(page).toHaveURL('/');
  await expect(page.getByRole('tab',{name:'Devices & Setup'})).toHaveAttribute('aria-selected','true');
  const queryModal = page.getByRole('dialog',{name:'Auto Wizard'});
  await expect(queryModal).toBeVisible();
  await expect(queryModal.getByText(/Speakers · AI-01/)).toBeVisible();
  await expect(queryModal.getByText(/LFX\/GFX/)).toHaveAttribute('aria-current','step');
  // page.goto has no user gesture, so Chromium may block the first Auto Wizard tone.
  await page.getByRole('button',{name:'Replay original and equalizer'}).click();
  await expect(page.getByRole('button',{name:'Yes, I hear it'})).toBeEnabled();
  await checkPage(page);
  await page.getByRole('button',{name:'Cancel'}).click();
  await expect(page.getByRole('alert')).toContainText('restored');
  restored(beforeQueryWizard,await snapshot(request));
  await page.reload();
  await expect(page.getByRole('tab',{name:'Equalizer'})).toHaveAttribute('aria-selected','true');
  await expect(queryModal).toBeHidden();

  // Opening /?wizard=1 while a wizard session is already open resumes it without starting a duplicate trial.
  expect((await request.post('/api/wizard',{data:{action:'start',device_id:'AI-04'}})).ok()).toBeTruthy();
  const activeQueryWizard = await snapshot(request);
  await page.goto('/?wizard=1');
  await expect(page).toHaveURL('/');
  await expect(queryModal.getByText(/Headphones · AI-04/)).toBeVisible();
  expect((await snapshot(request)).trace).toEqual(activeQueryWizard.trace);
  await page.getByRole('button',{name:'Cancel'}).click();
  await expect(page.getByRole('alert')).toContainText('restored');
  restored(beforeQueryWizard,await snapshot(request));

  // Opening /?wizard=1 with no playback devices clears the query string without opening the modal.
  await reset(request,'empty');
  await page.goto('/?wizard=1');
  await expect(page).toHaveURL('/');
  await expect(queryModal).toBeHidden();
  await expect(page.getByText(/No playback device is available/)).toBeVisible();

  // Native Tauri webview routes calls through ui_ipc and surfaces 400/409 refusal messages.
  const nativePage = await page.context().newPage();
  await nativePage.addInitScript(()=>{
    const calls: {command:string, args:unknown}[] = [];
    (window as unknown as {__nativeCalls:typeof calls}).__nativeCalls = calls;
    (window as unknown as {__TAURI_INTERNALS__:{invoke:(command:string,args?:object)=>Promise<unknown>}}).__TAURI_INTERNALS__ = {
      async invoke(command:string, args?:object) {
        calls.push({command, args});
        const req = (args ?? {}) as {method?:string, path?:string};
        if (req.method === 'GET' && req.path === '/api/eq') {
          return {status: 200, body: {enabled:true, preamp:0, mode:'Band15', preset_name:'flat', write_ms:1, bands:[{freq:100,gain:0,q:1.41}]}};
        }
        if (req.method === 'GET' && req.path === '/api/tray') {
          return {status: 200, body: {bypass:false, launch_at_startup:false, session_alive:true}};
        }
        if (req.method === 'GET' && req.path === '/api/devices') {
          return {status: 200, body: {devices:[{id:'AI-01',name:'Speakers',is_default:true,flow:'Playback',attached:false,mode:'LfxGfx',flags:{install_pre_mix:true,use_original_pre_mix:true,install_post_mix:true,use_original_post_mix:true,allow_silent_buffer_modification:false}}]}};
        }
        if (req.method === 'GET' && req.path === '/api/wizard') {
          return {status: 200, body: null};
        }
        if (req.method === 'POST' && req.path === '/api/apply') {
          return {status: 409, body: {error: 'Windows asked for permission and the request was cancelled.'}};
        }
        return {status: 400, body: {error: 'Unknown native operation'}};
      },
    };
  });
  await nativePage.goto('/');
  await nativePage.getByRole('tab',{name:'Devices & Setup'}).click();
  await nativePage.getByRole('button',{name:'Apply & Restart Audio'}).click();
  await expect(nativePage.getByRole('alert')).toContainText('permission and the request was cancelled');
  const nativeCalls = await nativePage.evaluate(()=>(window as unknown as {__nativeCalls:{command:string,args:{method:string,path:string,body?:unknown}}[]}).__nativeCalls);
  expect(nativeCalls.length).toBeGreaterThanOrEqual(5);
  for (const call of nativeCalls) expect(call.command).toBe('ui_ipc');
  expect(nativeCalls.some(c=>c.args.method==='POST' && c.args.path==='/api/apply' && typeof c.args.body==='object')).toBe(true);
  await checkPage(nativePage);
  await nativePage.close();
});
