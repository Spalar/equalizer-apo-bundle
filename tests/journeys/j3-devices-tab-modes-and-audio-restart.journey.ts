import { journey, expect, checkPage, reset, snapshot } from './support/journey';

journey('J3',['desktop','phone'],'Attach, change modes and detach',async({page,request})=>{
  const before = await reset(request);
  await page.goto('/');
  const setup = page.getByRole('tab',{name:'Devices & Setup'});
  await setup.click();
  const button = (name:string)=>page.getByRole('button',{name,exact:true});
  const headphones = page.getByRole('radio',{name:/Headphones.*AI-04/});
  await expect(page.getByRole('radio')).toHaveCount(2);
  await checkPage(page);
  await expect(page.getByRole('radio',{name:/AI-01.*Default/})).toBeChecked();
  await button('Capture').click();
  await expect(page.getByRole('radio')).toHaveCount(1);
  await expect(page.getByRole('radio',{name:/MIC-01/})).toBeChecked();
  await expect(button('Start Auto Wizard')).toBeDisabled();
  await button('Playback').click();
  await headphones.check();
  const mode = page.getByRole('combobox',{name:'APO mode'});
  const apply = button('Apply & Restart Audio');
  if (page.viewportSize()!.width>=1024) {
    for(const colorScheme of ['dark','light'] as const) {
      await page.emulateMedia({colorScheme});
      for(const hover of [false,true]) {
        if (hover) await apply.hover();
        else await page.mouse.move(0,0);
        const contrast = await apply.evaluate(control=>{
          const style = getComputedStyle(control);
          const canvas = document.createElement('canvas').getContext('2d')!;
          function luminance(color:string) {
            canvas.fillStyle = color;
            canvas.fillRect(0,0,1,1);
            const [r,g,b] = Array.from(canvas.getImageData(0,0,1,1).data,n=>n/255)
              .map(v=>v<=.04045?v/12.92:((v+.055)/1.055)**2.4);
            return .2126*r+.7152*g+.0722*b;
          }
          const a = luminance(style.color), b = luminance(style.backgroundColor);
          return (Math.max(a,b)+.05)/(Math.min(a,b)+.05);
        });
        expect(contrast).toBeGreaterThanOrEqual(4.5);
      }
    }
  }
  const flags = ['Pre-mix: Install APO','Pre-mix: Use original APO','Post-mix: Install APO','Post-mix: Use original APO','Allow silent buffer modification'];
  const flag = (name:string)=>page.getByRole('checkbox',{name,exact:true});
  await page.getByText('Troubleshooting').click();
  const reboot = page.getByText(/reboot|restart (your |the )?(computer|PC)/i);
  const dialogs:string[] = [];
  page.on('dialog',async dialog=>{ dialogs.push(dialog.message()); await dialog.dismiss() });
  async function attach(name:string,slots:number[],off=-1) {
    await mode.selectOption({label:'Install as '+name});
    const start = Date.now();
    const response = page.waitForResponse(r=>r.url().endsWith('/api/apply'));
    await apply.click();
    expect((await response).ok()).toBeTruthy();
    await expect(page.getByText('Windows Audio restarted. '+name+' · APO verified active.')).toBeVisible();
    expect(Date.now()-start).toBeLessThanOrEqual(10000);
    await expect(headphones).toHaveAccessibleName(new RegExp('Installed · '+name));
    await expect(reboot).toHaveCount(0);
    expect(dialogs).toEqual([]);
    const state = await snapshot(request);
    expect(state.services).toEqual({Audiosrv:true,AudioEndpointBuilder:true});
    expect(state.trace.slice(-2)[0]).toBe('restart AI-04');
    const values = state.registry['AI-04'].values;
    const wrappers = ['{EACD2258-FCAC-4FF4-B36D-419E924A6D79}','{EC1CC9CE-FAED-4822-828A-82A81A6F018F}'];
    for(const [index,slot] of slots.entries()) {
      const key = '{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},'+slot;
      expect(values[key]).toBe(index===off?before.registry['AI-04'].values[key]:wrappers[index]);
    }
  }
  async function reloadSetup() {
    await page.reload();
    await setup.click();
    await headphones.check();
    await page.getByText('Troubleshooting').click();
    await expect(flag(flags[0])).toBeVisible();
    await checkPage(page);
  }
  for(const off of [0,1]) {
    await flag(flags[off*2]).uncheck();
    await attach('LFX/GFX',[1,2],off);
    await reloadSetup();
    for(const i of [0,1]) await expect(flag(flags[i*2])).toBeChecked({checked:i!==off});
    await flag(flags[off*2]).check();
  }
  await attach('LFX/GFX',[1,2]);
  await flag(flags[1]).uncheck();
  await flag(flags[3]).uncheck();
  await flag(flags[4]).check();
  await attach('SFX/EFX',[5,7]);
  await reloadSetup();
  await expect(mode).toHaveValue('SfxEfx');
  for(const [i,name] of flags.entries()) await expect(flag(name)).toBeChecked({checked:i%2===0});
  await attach('SFX/MFX',[5,6]);
  await button('Detach APO').click();
  await expect(page.getByText(/APO verified inactive/)).toBeVisible();
  await expect(headphones).toHaveAccessibleName(/Not installed/);
  await expect(reboot).toHaveCount(0);
  expect(dialogs).toEqual([]);
  const after = await snapshot(request);
  expect(after.registry).toEqual(before.registry);
  expect(after.config_bytes).toEqual(before.config_bytes);
  expect(after.services).toEqual(before.services);
  await reset(request,'empty');
  await page.reload();
  await setup.click();
  await expect(page.getByText(/No audio devices found/)).toBeVisible();
  await expect(apply).toBeDisabled();
  await checkPage(page);
});
