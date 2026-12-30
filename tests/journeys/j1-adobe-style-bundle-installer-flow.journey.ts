import { test, type Page } from '@playwright/test';
import { journey, expect, checkPage, reset, fault, snapshot } from './support/journey';

async function seed(request: Parameters<typeof reset>[0], fixture = 'default') {
  await reset(request, fixture);
  const state = await snapshot(request);
  expect(state.fixture).toBe(fixture);
  expect(state.trace).toEqual([]);
  expect(state.faults).toEqual([]);
  expect(state.wizard).toBeNull();
  expect(state.installer.launched).toBe(false);
  expect(state.installer.progress).toBe(0);
  expect(state.installer.stage).toBe('idle');
}

journey('J1', ['desktop','phone'], 'Adobe style bundle installer flow', async ({ page, request }) => {
  await seed(request);
  await page.goto('/installer');
  await checkPage(page);
  await expect(page.getByRole('heading', { name: 'EQ APO' })).toBeVisible();
  await expect(page.getByText('Version 1.0 · Windows 64-bit')).toBeVisible();
  const highlights = page.getByRole('region', { name: 'Highlights' });
  await expect(highlights.getByText('Process playback on the devices you choose.')).toBeVisible();
  await page.getByRole('button', { name: 'Next highlight' }).click();
  await expect(highlights.getByText('Restarts Windows Audio without a PC reboot.')).toBeVisible();
  await page.getByRole('button', { name: 'Next highlight' }).click();
  await expect(highlights.getByText('Hear original and equalizer, then keep or roll back.')).toBeVisible();
  await page.getByRole('button', { name: 'Previous highlight' }).click();
  await expect(page.getByText(/GPL-2.0/)).toBeVisible();
  await expect(page.getByText(/unmodified Equalizer APO 1.4.2 setup with \/S/)).toBeVisible();
  await expect(page.getByRole('button', { name: 'Install', exact: true })).toBeVisible();
  await expect(page.getByRole('status')).toHaveText('idle');
  await expect(page.getByRole('progressbar')).toHaveJSProperty('value', 0);
  await expect(page.getByRole('list', { name: 'Install steps' }).getByText(/Install Equalizer APO/)).toBeVisible();
  await expect(page.getByRole('list', { name: 'Install steps' }).getByText(/Install EQ APO/)).toBeVisible();

  const button = (p:Page,name:string) => p.getByRole('button',{name,exact:true});
  const progress = (p:Page) => p.getByRole('progressbar',{name:'Installation progress'});
  function observeProgress(p:Page) {
    return progress(p).evaluate(el=>new Promise<number[]>(resolve=>{
      const bar = el as HTMLProgressElement;
      const seen = [bar.value];
      const observer = new MutationObserver(()=>{
        seen.push(bar.value);
        if (bar.value===100) {
          observer.disconnect();
          resolve(seen);
        }
      });
      observer.observe(bar,{attributes:true,attributeFilter:['value']});
    }));
  }
  function expectNonDecreasing(values:number[]) {
    for (let i=1;i<values.length;i++)
      expect(values[i]).toBeGreaterThanOrEqual(values[i-1]);
  }
  const launch = 'Launch App & Auto Wizard';
  const trace = async () => (await snapshot(request)).trace.filter((s:string)=>s.startsWith('installer '));
  async function capture(name:string) {
    await test.info().attach(name,{body:await page.screenshot({fullPage:true}),contentType:'image/png'});
  }
  async function handoff(p:Page) {
    await button(p,launch).click();
    await expect(p).toHaveURL('/');
    await expect(p.getByRole('tab')).toHaveCount(2);
    await expect(p.getByRole('tab',{name:'Equalizer'})).toBeVisible();
    await expect(p.getByRole('tab',{name:'Devices & Setup'})).toBeVisible();
    await expect(p.getByRole('dialog',{name:'Auto Wizard'})).toBeVisible();
    await expect(button(p,'Yes, I hear it')).toBeEnabled();
    await checkPage(p);
    expect((await trace()).filter((s:string)=>s==='installer launch')).toHaveLength(1);
    await button(p,'Cancel').click();
    await expect(p.getByRole('dialog')).toHaveCount(0);
  }
  async function fresh(faultName?:string) {
    await seed(request);
    if (faultName) await fault(request,faultName);
    const context = await page.context().browser()!.newContext({baseURL:process.env.BASE_URL,viewport:page.viewportSize()});
    return context.newPage();
  }
  await capture('showcase');
  const steps = page.getByRole('list',{name:'Install steps'});
  await expect(steps.getByRole('listitem').filter({hasText:'pending'})).toHaveCount(4);
  const transitions = steps.evaluate(list=>new Promise<string[]>(resolve=>{
    const seen:string[] = [];
    const observer = new MutationObserver(()=>{
      const current = [...list.children].find(li=>li.textContent?.endsWith('active'))?.textContent;
      if (current && current!==seen.at(-1)) seen.push(current);
      if (list.lastElementChild?.textContent?.endsWith('complete')) {
        observer.disconnect();
        resolve(seen);
      }
    });
    observer.observe(list,{subtree:true,childList:true,characterData:true});
  }));
  const progressValues = observeProgress(page);
  await button(page,'Install').click();
  await expect(page.getByRole('status')).toHaveText('complete');
  expect(await transitions).toEqual(['Check package · active','Install Equalizer APO · active','Install EQ APO · active','Finish · active']);
  const simProgress = await progressValues;
  expectNonDecreasing(simProgress);
  expect(simProgress).toEqual([0,25,50,75,100]);
  await expect(steps.getByRole('listitem').filter({hasText:'complete'})).toHaveCount(4);
  await expect(progress(page)).toHaveJSProperty('value',100);
  expect(await trace()).toEqual(['installer /S']);
  await capture('completion');
  await checkPage(page);
  await handoff(page);

  await page.goto('/installer');
  await expect(page.getByRole('status')).toHaveText('present');
  await button(page,'Install').click();
  await expect(page.getByText('Install Equalizer APO · skipped')).toBeVisible();
  await expect(page.getByRole('status')).toHaveText('complete');
  expect(await trace()).toEqual(['installer /S','installer launch','installer skip /S']);
  await checkPage(page);

  const present = await fresh('installer_present');
  await present.goto('/installer');
  await expect(present.getByRole('status')).toHaveText('present');
  await expect(present.getByText('Equalizer APO is installed.')).toBeVisible();
  await checkPage(present);
  await button(present,'Install').click();
  await expect(present.getByText('Install Equalizer APO · skipped')).toBeVisible();
  await expect(present.getByText('Install EQ APO · complete')).toBeVisible();
  await expect(present.getByRole('status')).toHaveText('complete');
  expect(await trace()).toEqual(['installer skip /S']);
  await handoff(present);
  await present.context().close();

  for (const action of ['Retry','Abort']) {
    const p = await fresh('installer_failure');
    await p.goto('/installer');
    await button(p,'Install').click();
    await expect(p.getByRole('alert')).toContainText('setup failed');
    await expect(button(p,launch)).toHaveCount(0);
    expect(await trace()).toEqual(['installer failure']);
    await checkPage(p);
    if (action==='Retry') await seed(request); // Only a fixture reset clears persistent faults.
    await button(p,action).click();
    await expect(p.getByRole('alert')).toHaveCount(0);
    if (action==='Retry') {
      await expect(p.getByRole('status')).toHaveText('complete');
      expect(await trace()).toEqual(['installer reset','installer /S']);
      await handoff(p);
    } else {
      await expect(p.getByRole('status')).toHaveText('idle');
      await expect(progress(p)).toHaveJSProperty('value',0);
      await expect(button(p,launch)).toHaveCount(0);
      expect(await trace()).toEqual(['installer failure','installer reset']);
    }
    await p.context().close();
  }

  const p = await fresh();
  await p.emulateMedia({reducedMotion:'reduce'});
  for (const op of ['status','launch']) {
    await p.route('**/api/installer/'+op,r=>r.fulfill({status:503,json:{error:op+' unavailable'}}),{times:1});
  }
  await p.goto('/installer');
  await expect(p.getByRole('alert')).toContainText('status unavailable');
  await expect(button(p,'Abort')).toHaveCount(0);
  await button(p,'Retry').click();
  await expect(p.getByRole('status')).toHaveText('idle');
  expect(await trace()).toEqual([]);
  await checkPage(p);
  await button(p,'Install').click();
  await button(p,launch).click();
  await expect(p.getByRole('alert')).toContainText('launch unavailable');
  await expect(button(p,'Abort')).toHaveCount(0);
  await button(p,'Retry').click();
  await expect(p.getByRole('dialog',{name:'Auto Wizard'})).toBeVisible();
  expect(await trace()).toEqual(['installer /S','installer launch']);
  await checkPage(p);
  await p.context().close();

  for (const ready of [true,false]) {
    const host = await fresh();
    let stage = 'ready';
    let finish!:()=>void;
    const waiting = new Promise<void>(resolve=>{finish=resolve});
    await host.route('**/api/installer/*',async route=>{
      if (route.request().url().endsWith('/start')) {
        stage='verifying';
        await waiting;
        stage='complete';
      }
      await route.fulfill({json:{stage,present:stage==='ready'?ready:stage!=='verifying',progress:stage==='complete'?100:0}});
    });
    await host.goto('/installer');
    await expect(host.getByRole('status')).toHaveText('ready');
    await checkPage(host);
    await button(host,'Install').click();
    await expect(host.getByText('Check package · active')).toBeVisible();
    if (ready) await expect(host.getByText('Install Equalizer APO · skipped')).toBeVisible();
    else {
      stage='installing_app';
      await expect(host.getByText('Install EQ APO · active')).toBeVisible();
    }
    finish();
    await expect(host.getByRole('status')).toHaveText('complete');
    await expect(host.getByText('Install Equalizer APO · skipped')).toBeVisible();
    await host.context().close();
  }

  {
    const host = await fresh();
    let stage = 'ready';
    let finish!:()=>void;
    const waiting = new Promise<void>(resolve=>{finish=resolve});
    await host.route('**/api/installer/*',async route=>{
      if (route.request().url().endsWith('/start')) {
        stage='verifying';
        await waiting;
        stage='complete';
      }
      const value = stage==='complete' ? 100 : stage==='installing_apo' ? 35 : 0;
      await route.fulfill({json:{stage,present:stage==='complete',progress:value,launched:false,error:null}});
    });
    await host.goto('/installer');
    await expect(host.getByRole('status')).toHaveText('ready');
    await expect(progress(host)).toHaveJSProperty('value',0);
    await checkPage(host);
    const nativeProgress = observeProgress(host);
    await button(host,'Install').click();
    await expect(host.getByText('Check package · active')).toBeVisible();
    stage = 'installing_apo';
    await expect(host.getByText('Install Equalizer APO · active')).toBeVisible();
    await expect(progress(host)).toHaveJSProperty('value',35);
    finish();
    await expect(host.getByRole('status')).toHaveText('complete');
    await expect(button(host,launch)).toBeVisible();
    const observed = await nativeProgress;
    expectNonDecreasing(observed);
    expect(observed).toContain(35);
    expect(observed).toContain(50);
    expect(observed).toContain(75);
    expect(observed).toContain(100);
    await host.context().close();
  }

  const delayed = await fresh();
  await delayed.goto('/installer');
  await expect(delayed.getByRole('status')).toHaveText('idle');
  await checkPage(delayed);
  let release!:()=>void;
  const held = new Promise<void>(resolve=>{release=resolve});
  await delayed.route('**/api/installer/start',async route=>{
    await held;
    await route.fulfill({json:{stage:'complete',progress:100,present:true}});
  });
  await delayed.route('**/api/installer/status',async route=>{
    await held;
    await route.fulfill({json:{stage:'installing_app',progress:35,present:true}});
  });
  const poll = delayed.waitForRequest('**/api/installer/status');
  await button(delayed,'Install').click();
  await poll;
  await button(delayed,'Abort').click();
  await expect(delayed.getByRole('status')).toHaveText('idle');
  const responses = ['start','status'].map(op=>delayed.waitForResponse('**/api/installer/'+op));
  release();
  await Promise.all(responses);
  await checkPage(delayed);
  await expect(delayed.getByRole('status')).toHaveText('idle');
  await expect(progress(delayed)).toHaveJSProperty('value',0);
  await expect(button(delayed,launch)).toHaveCount(0);
  await delayed.context().close();

  for (const [error, resetAction] of [
    ['Setup exited with code 42','Abort'],
    ['Invalid SHA-256 for eqapo-modern.exe','Reset'],
  ] as const) {
    const host = await fresh();
    await host.route('**/api/installer/start',route=>route.fulfill({json:{stage:'error',progress:35,present:false,launched:false,error}}),{times:1});
    await host.goto('/installer');
    await button(host,'Install').click();
    await expect(host.getByRole('alert')).toContainText(error);
    await expect(host.getByRole('alert')).toContainText(error.includes('42')?'may have made changes':'new copy');
    await expect(progress(host)).toHaveJSProperty('value',35);
    await expect(button(host,launch)).toHaveCount(0);
    await checkPage(host);
    await button(host,resetAction).click();
    await expect(host.getByRole('alert')).toHaveCount(0);
    await expect(host.getByRole('status')).toHaveText('idle');
    await expect(progress(host)).toHaveJSProperty('value',0);
    const followUp = observeProgress(host);
    await button(host,'Install').click();
    await expect(host.getByRole('status')).toHaveText('complete');
    await expect(button(host,launch)).toBeVisible();
    const rerun = await followUp;
    expectNonDecreasing(rerun);
    expect(rerun[0]).toBe(0);
    expect(rerun).toContain(25);
    expect(rerun).toContain(50);
    expect(rerun).toContain(75);
    expect(rerun).toContain(100);
    await host.context().close();
  }
});
