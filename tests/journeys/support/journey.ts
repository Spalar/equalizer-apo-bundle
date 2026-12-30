import { test, expect, Page, APIRequestContext } from '@playwright/test';
import AxeBuilder from '@axe-core/playwright';
export { expect };
export function journey(id: string, widths: string[], title: string,
    body: (use: { page: Page; request: APIRequestContext }) => Promise<void>) {
  test(`${id}: ${title}`, async ({ page, request }, info) => {
    test.skip(!(widths.length ? widths : ['desktop']).includes(info.project.name), 'not one of its widths');
    await body({ page, request });
  });
}
export async function checkPage(page: Page) {
  await page.waitForLoadState('load');
  const axe = await new AxeBuilder({ page }).analyze();
  const measured = await page.evaluate(() => new Promise<{ load_ms: number; cls: number }>((done) => {
    let cls = 0;
    new PerformanceObserver((list) => {
      for (const entry of list.getEntries() as (PerformanceEntry & { hadRecentInput: boolean; value: number })[])
        if (!entry.hadRecentInput) cls += entry.value;
    }).observe({ type: 'layout-shift', buffered: true });
    const nav = performance.getEntriesByType('navigation')[0] as PerformanceNavigationTiming | undefined;
    setTimeout(() => done({ load_ms: Math.round(nav ? nav.loadEventEnd - nav.startTime : 0), cls }), 500);
  }));
  test.info().annotations.push({ type: 'budget', description: JSON.stringify({ url: page.url(), ...measured,
    axe: axe.violations.map((v) => ({ id: v.id, impact: v.impact, nodes: v.nodes.length })) }) });
  return measured;
}

export async function reset(request: APIRequestContext, fixture = 'default') {
  const response = await request.put('/api/sim/state', {data:{fixture}});
  expect(response.ok()).toBeTruthy();
  return response.json();
}

export async function fault(request: APIRequestContext, fault: string) {
  expect((await request.post('/api/sim/fault', {data:{fault}})).ok()).toBeTruthy();
}

export async function snapshot(request: APIRequestContext) {
  return (await request.get('/api/sim/state')).json();
}

export function restored(before: any, after: any) {
  for (const key of ['registry','config_bytes','services','devices'])
    expect(after[key]).toEqual(before[key]);
}
