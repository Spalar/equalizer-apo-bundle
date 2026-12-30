import { journey, expect, checkPage, reset, fault, snapshot, restored } from './support/journey';

journey('J4',['desktop','phone'],'Wizard saves, cancels and restores the selected device',async({page,request})=>{
  const button = (name:string)=>page.getByRole('button',{name,exact:true});
  const start = button('Start Auto Wizard');
  const yes = button('Yes, I hear it');
  const no = button('No, try next mode');
  const modal = page.getByRole('dialog',{name:'Auto Wizard'});
  const alert = page.getByRole('alert');
  async function open() {
    const before = await reset(request);
    await page.goto('/');
    await page.getByRole('tab',{name:'Devices & Setup'}).click();
    await page.getByRole('radio',{name:/AI-04/}).check();
    await checkPage(page);
    return before;
  }
  async function round(mode:string) {
    await expect(modal.getByText(/Headphones · AI-04/)).toBeVisible();
    await expect(modal.getByText(new RegExp(mode))).toHaveAttribute('aria-current','step');
    await expect(yes).toBeEnabled();
    const state = await snapshot(request);
    expect(state.wizard).toMatchObject({device_id:'AI-04',phase:'eq'});
    expect(state.trace.slice(-3)).toEqual(['restart AI-04','wizard play AI-04 bypass','wizard play AI-04 eq']);
  }
  const initial = await open();
  const other = await page.context().newPage();
  await other.goto('/');
  await other.getByRole('tab',{name:'Devices & Setup'}).click();
  await expect(other.getByRole('radio',{name:/AI-01/})).toBeChecked();
  await checkPage(other);
  await page.screenshot({path:`/tmp/journeys/devices-${page.viewportSize()!.width}.png`});
  await start.click();
  await round('LFX/GFX');
  await page.screenshot({path:`/tmp/journeys/wizard-${page.viewportSize()!.width}.png`});
  await checkPage(page);
  const trial = await snapshot(request);
  await other.getByRole('button',{name:'Start Auto Wizard'}).click();
  const otherModal = other.getByRole('dialog',{name:'Auto Wizard'});
  await expect(otherModal.getByText(/Headphones · AI-04/)).toBeVisible();
  await expect(otherModal.getByRole('button',{name:/Yes/})).toBeDisabled();
  expect((await snapshot(request)).trace).toEqual(trial.trace);
  await otherModal.getByRole('button',{name:'Cancel'}).click();
  await expect(other.getByRole('alert')).toContainText('restored');
  restored(initial,await snapshot(request));
  await other.getByRole('radio',{name:/AI-01/}).check();
  await other.getByRole('button',{name:'Start Auto Wizard'}).click();
  await expect(otherModal.getByRole('button',{name:/Yes/})).toBeEnabled();
  const replacement = await snapshot(request);
  await yes.click();
  await expect(modal.getByText(/AI-01/)).toBeVisible();
  await expect(yes).toBeDisabled();
  expect((await snapshot(request)).trace).toEqual(replacement.trace);
  await button('Cancel').click();
  await expect(alert).toContainText('restored');
  restored(initial,await snapshot(request));
  await otherModal.getByRole('button',{name:'Cancel'}).click();
  await expect(otherModal).toBeHidden();

  // Same-device cancel and restart (both via another tab and via external POST /api/wizard) must invalidate stale dialogs.
  await page.getByRole('radio',{name:/AI-04/}).check();
  await start.click();
  await round('LFX/GFX');
  await other.getByRole('radio',{name:/AI-04/}).check();
  await other.getByRole('button',{name:'Start Auto Wizard'}).click();
  await expect(otherModal.getByText(/Headphones · AI-04/)).toBeVisible();
  await otherModal.getByRole('button',{name:'Cancel'}).click();
  await expect(other.getByRole('alert')).toContainText('restored');
  await other.getByRole('radio',{name:/AI-04/}).check();
  await other.getByRole('button',{name:'Start Auto Wizard'}).click();
  await expect(otherModal.getByRole('button',{name:/Yes/})).toBeEnabled();
  const sameDeviceTab = await snapshot(request);
  await yes.click();
  await expect(modal.getByText(/Headphones · AI-04/)).toBeVisible();
  await expect(modal.getByRole('alert')).toContainText('another window');
  await expect(yes).toBeDisabled();
  expect((await snapshot(request)).trace).toEqual(sameDeviceTab.trace);
  await button('Cancel').click();
  await expect(alert).toContainText('restored');
  restored(initial,await snapshot(request));
  await other.close();

  await page.getByRole('radio',{name:/AI-04/}).check();
  await start.click();
  await round('LFX/GFX');

  // Invalid or capture device IDs return validation errors without corrupting the active trial.
  const activeBeforeInvalid = await snapshot(request);
  const badDevice = await request.post('/api/wizard',{data:{action:'start',device_id:'NOPE'}});
  expect(badDevice.status()).toBe(404);
  expect((await badDevice.json()).error).toMatch(/unknown device/i);
  const captureDevice = await request.post('/api/wizard',{data:{action:'start',device_id:'MIC-01'}});
  expect(captureDevice.status()).toBe(409);
  expect((await captureDevice.json()).error).toMatch(/playback device/i);
  const oversizedDevice = await request.post('/api/wizard',{data:{action:'start',device_id:'d'.repeat(257)}});
  expect(oversizedDevice.status()).toBe(400);
  expect((await oversizedDevice.json()).error).toMatch(/too long/i);
  expect(await snapshot(request)).toEqual(activeBeforeInvalid);

  // Advancing mode within the same trial_id must still invalidate a stale round confirmation.
  expect((await request.post('/api/wizard',{data:{action:'report_not_heard'}})).ok()).toBeTruthy();
  const sameTrialAdvanced = await snapshot(request);
  expect(sameTrialAdvanced.wizard).toMatchObject({
    device_id:'AI-04',mode:'SfxEfx',phase:'eq',trial_id:activeBeforeInvalid.wizard.trial_id,
  });
  await yes.click();
  await expect(modal.getByText(/Headphones · AI-04/)).toBeVisible();
  await expect(modal.getByText(/SFX\/EFX/)).toHaveAttribute('aria-current','step');
  await expect(modal.getByRole('alert')).toContainText('another window');
  await expect(yes).toBeDisabled();
  expect((await snapshot(request)).wizard.phase).toBe('eq');
  expect((await snapshot(request)).trace).toEqual(sameTrialAdvanced.trace);
  await button('Cancel').click();
  await expect(alert).toContainText('restored');
  restored(initial,await snapshot(request));

  await page.getByRole('radio',{name:/AI-04/}).check();
  await start.click();
  await round('LFX/GFX');
  expect((await request.post('/api/wizard',{data:{action:'cancel'}})).ok()).toBeTruthy();
  expect((await request.post('/api/wizard',{data:{action:'start',device_id:'AI-04'}})).ok()).toBeTruthy();
  const sameDeviceExternal = await snapshot(request);
  await yes.click();
  await expect(modal.getByText(/Headphones · AI-04/)).toBeVisible();
  await expect(modal.getByRole('alert')).toContainText('another window');
  await expect(yes).toBeDisabled();
  expect((await snapshot(request)).trace).toEqual(sameDeviceExternal.trace);
  await button('Cancel').click();
  await expect(alert).toContainText('restored');
  restored(initial,await snapshot(request));

  // Cancelled wizard on an unattached device must not leave a stale pre-attach config file.
  expect((await request.put('/api/eq',{data:{enabled:true,preamp:5,mode:'Band15',preset_name:'custom'}})).ok()).toBeTruthy();
  const postCancelConfig = (await snapshot(request)).config_bytes;
  expect(postCancelConfig).toContain('Preamp: 5.0 dB');
  expect((await request.post('/api/apply',{data:{device_id:'AI-04',mode:'LfxGfx',attach:true}})).ok()).toBeTruthy();
  expect((await request.post('/api/apply',{data:{device_id:'AI-04',mode:'LfxGfx',attach:false}})).ok()).toBeTruthy();
  expect((await snapshot(request)).config_bytes).toEqual(postCancelConfig);
  await reset(request);

  // Fixture reset clears the trace; a new start must still get a distinct trial_id.
  await page.getByRole('radio',{name:/AI-04/}).check();
  await start.click();
  await round('LFX/GFX');
  const beforeReset = await snapshot(request);
  expect(beforeReset.wizard.trial_id).toEqual(expect.any(Number));
  await reset(request);
  expect((await request.post('/api/wizard',{data:{action:'start',device_id:'AI-04'}})).ok()).toBeTruthy();
  const afterReset = await snapshot(request);
  expect(afterReset.wizard).toMatchObject({device_id:'AI-04',phase:'eq'});
  expect(afterReset.wizard.trial_id).not.toEqual(beforeReset.wizard.trial_id);
  expect(afterReset.trace.slice(-3)).toEqual(['restart AI-04','wizard play AI-04 bypass','wizard play AI-04 eq']);
  await yes.click();
  await expect(modal.getByText(/Headphones · AI-04/)).toBeVisible();
  await expect(modal.getByRole('alert')).toContainText('another window');
  await expect(yes).toBeDisabled();
  expect((await snapshot(request)).wizard.phase).toBe('eq');
  expect((await snapshot(request)).trace).toEqual(afterReset.trace);
  expect((await request.post('/api/wizard',{data:{action:'cancel'}})).ok()).toBeTruthy();
  await page.reload();
  await page.getByRole('tab',{name:'Devices & Setup'}).click();
  await expect(page.getByRole('radio',{name:/AI-04/})).toBeVisible();
  restored(initial,await snapshot(request));

  // Second open editors attempting EQ, bypass, and device apply during an active trial must be refused and resume setup.
  const eqEditor = await page.context().newPage();
  const bypassEditor = await page.context().newPage();
  const trayEditor = await page.context().newPage();
  const deviceEditor = await page.context().newPage();
  await Promise.all([eqEditor.goto('/'), bypassEditor.goto('/'), trayEditor.goto('/'), deviceEditor.goto('/')]);
  await expect(eqEditor.getByRole('spinbutton',{name:'Preamp dB'})).toHaveValue('0');
  await expect(bypassEditor.getByRole('switch')).toBeChecked();
  await expect(trayEditor.getByRole('button',{name:'Tray',exact:true})).toBeVisible();
  await deviceEditor.getByRole('tab',{name:'Devices & Setup'}).click();
  await expect(deviceEditor.getByRole('radio',{name:/AI-01/})).toBeChecked();

  await page.getByRole('radio',{name:/AI-04/}).check();
  await start.click();
  await round('LFX/GFX');
  const activeSnapshot = await snapshot(request);

  await eqEditor.getByRole('spinbutton',{name:'Preamp dB'}).fill('-8');
  await eqEditor.getByRole('spinbutton',{name:'Preamp dB'}).press('Enter');
  await expect(eqEditor.getByRole('dialog',{name:'Auto Wizard'})).toBeVisible();
  await expect(eqEditor.getByRole('dialog',{name:'Auto Wizard'}).getByRole('alert')).toContainText('Auto Wizard is running');
  await expect(eqEditor.getByRole('dialog',{name:'Auto Wizard'}).getByRole('button',{name:/Yes/})).toBeDisabled();

  await bypassEditor.getByRole('switch').click();
  await expect(bypassEditor.getByRole('dialog',{name:'Auto Wizard'})).toBeVisible();
  await expect(bypassEditor.getByRole('dialog',{name:'Auto Wizard'}).getByRole('alert')).toContainText('Auto Wizard is running');

  await trayEditor.getByRole('button',{name:'Tray',exact:true}).click();
  await trayEditor.getByRole('button',{name:'Bypass',exact:true}).click();
  await expect(trayEditor.getByRole('dialog',{name:'Auto Wizard'})).toBeVisible();
  await expect(trayEditor.getByRole('dialog',{name:'Auto Wizard'}).getByRole('alert')).toContainText('Auto Wizard is running');

  await deviceEditor.getByRole('button',{name:'Apply & Restart Audio',exact:true}).click();
  await expect(deviceEditor.getByText(/APO verified active/)).toHaveCount(0);
  await expect(deviceEditor.getByRole('dialog',{name:'Auto Wizard'})).toBeVisible();
  await expect(deviceEditor.getByRole('dialog',{name:'Auto Wizard'}).getByRole('alert')).toContainText('Auto Wizard is running');

  const duringActive = await snapshot(request);
  expect(duringActive.trace).toEqual(activeSnapshot.trace);
  expect(duringActive.config_bytes).toEqual(activeSnapshot.config_bytes);
  expect(duringActive.tray.bypass).toBe(false);
  expect(duringActive.devices.devices.find((d:{id:string})=>d.id==='AI-01').attached).toBe(false);
  const liveEq = await (await request.get('/api/eq')).json();
  expect(liveEq).toMatchObject({preamp:0,enabled:true});

  await checkPage(eqEditor);
  await checkPage(bypassEditor);
  await checkPage(trayEditor);
  await checkPage(deviceEditor);
  await Promise.all([eqEditor.close(), bypassEditor.close(), trayEditor.close(), deviceEditor.close()]);
  await button('Cancel').click();
  await expect(alert).toContainText('restored');
  restored(initial,await snapshot(request));
  await page.getByRole('radio',{name:/AI-04/}).check();
  await start.click();
  await round('LFX/GFX');
  const beforeReload = await snapshot(request);
  await page.reload();
  await expect(modal.getByText(/Headphones · AI-04/)).toBeVisible();
  await expect(yes).toBeDisabled();
  await checkPage(page);
  expect((await snapshot(request)).trace).toEqual(beforeReload.trace);
  await button('Cancel').click();
  await expect(alert).toContainText('restored');
  restored(initial,await snapshot(request));

  const mode = page.getByRole('combobox',{name:'APO mode'});
  await mode.selectOption('SfxMfx');
  await page.getByText('Troubleshooting').click();
  const silent = page.getByRole('checkbox',{name:'Allow silent buffer modification'});
  await silent.check();
  await page.keyboard.press('Control+Shift+w');
  await round('LFX/GFX');
  await no.click();
  await round('SFX/EFX');
  await yes.click();
  await expect(page.getByText('SFX/EFX saved. APO verified active.')).toBeVisible();
  await expect(page.getByRole('radio',{name:/AI-04.*Installed · SFX\/EFX/})).toBeChecked();
  await expect(mode).toHaveValue('SfxEfx');
  if (!await silent.isVisible()) await page.getByText('Troubleshooting').click();
  await expect(silent).not.toBeChecked();
  await button('Apply & Restart Audio').click();
  await expect(page.getByText(/Windows Audio restarted.*SFX\/EFX/)).toBeVisible();
  const saved = await snapshot(request);
  expect(saved.devices.devices.find((d:{id:string})=>d.id==='AI-04')).toMatchObject({
    mode:'SfxEfx',flags:{allow_silent_buffer_modification:false}
  });
  expect(saved.wizard.phase).toBe('saved');
  await start.click();
  await round('LFX/GFX');
  await no.click();
  await round('SFX/EFX');
  await button('Cancel').click();
  await expect(alert).toContainText('restored');
  restored(saved,await snapshot(request));

  const before = await open();
  await fault(request,'endpoint_removed');
  await start.click();
  await expect(modal.getByRole('alert')).toContainText('removed');
  await expect(yes).toBeDisabled();
  await expect(no).toBeDisabled();
  await checkPage(page);
  const loss = await snapshot(request);
  expect(loss.trace).toContain('restart AI-04');
  expect(loss.trace.join(' ')).not.toMatch(/AI-01|wizard play/);
  expect(loss.wizard.phase).toBe('failed');
  restored(before,loss);
  await button('Cancel').click();
  await expect(modal).toBeHidden();

  // Fault during wizard start and mode advance must roll back cleanly without leaving a stuck active modal.
  const beforeUacStart = await open();
  await fault(request,'uac_cancel');
  await start.click();
  await expect(modal.getByRole('alert')).toContainText('cancelled');
  await expect(yes).toBeDisabled();
  await expect(no).toBeDisabled();
  await button('Cancel').click();
  await expect(modal).toBeHidden();
  await expect(alert).toContainText('cancelled');
  const afterUacStart = await snapshot(request);
  expect(afterUacStart.wizard.phase).toBe('failed');
  restored(beforeUacStart,afterUacStart);

  const beforeAdvanceFault = await open();
  await start.click();
  await round('LFX/GFX');
  await fault(request,'service_lock');
  await no.click();
  await expect(modal.getByRole('alert')).toContainText('locked');
  await expect(yes).toBeDisabled();
  await expect(no).toBeDisabled();
  await button('Cancel').click();
  await expect(modal).toBeHidden();
  await expect(alert).toContainText('locked');
  const afterAdvanceFault = await snapshot(request);
  expect(afterAdvanceFault.wizard.phase).toBe('failed');
  restored(beforeAdvanceFault,afterAdvanceFault);

  await open();
  await start.click();
  for (const mode of ['LFX/GFX','SFX/EFX','SFX/MFX']) {
    await round(mode);
    await no.click();
  }
  await expect(alert).toContainText('None of the equalizer modes');
  await checkPage(page);
  const after = await snapshot(request);
  expect(after.trace).toEqual([...Array(3).fill(['restart AI-04','wizard play AI-04 bypass','wizard play AI-04 eq']).flat(),'wizard restore','wizard exhausted']);
  restored(before,after);

  await page.addInitScript(()=>{window.AudioContext = class {constructor(){throw Error('No sound')}} as any});
  await open();
  await start.click();
  await expect(modal.getByRole('alert')).toContainText('could not play');
  await checkPage(page);
  await expect(yes).toBeDisabled();
  await button('Cancel').click();
  await expect(alert).toContainText('restored');
  restored(before,await snapshot(request));
});
