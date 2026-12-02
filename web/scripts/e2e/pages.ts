import { chromium, type BrowserContextOptions } from 'playwright-core';
import { check, failures, gateway, startGateway, admin } from './gateway';

interface Tenant {
  id: number;
  api_key: string;
}

const child = await startGateway();
const browser = await chromium.launch({ executablePath: process.env.CHROME || undefined, args: ['--no-sandbox'] });
try {
  const tenant = await admin<Tenant>('POST', '/admin/tenants', { name: 'Pages Shop' });
  await admin('POST', `/admin/tenants/${tenant.id}/providers`, { method: 'lightning', provider_type: 'mock', name: 'ln', config: {} });
  const r = await fetch(`${gateway}/v1/payments`, {
    method: 'POST',
    headers: { authorization: `Bearer ${tenant.api_key}`, 'content-type': 'application/json' },
    body: JSON.stringify({ reference: 'pages-1', amount: 1500, currency: 'EUR' }),
  });
  const payment = (await r.json()) as { id: string };
  const newPayment = async (reference: string) =>
    (await (
      await fetch(`${gateway}/v1/payments`, {
        method: 'POST',
        headers: { authorization: `Bearer ${tenant.api_key}`, 'content-type': 'application/json' },
        body: JSON.stringify({ reference, amount: 2500, currency: 'EUR' }),
      })
    ).json()) as { id: string };

  const providers = await admin<{ id: number }[]>('GET', `/admin/tenants/${tenant.id}/providers`);
  const providerId = providers[0].id;
  const attempt = await fetch(`${gateway}/pay/${payment.id}/attempts`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ provider_id: providerId }),
  });
  if (!attempt.ok) throw new Error(`attempt ${attempt.status}`);
  const detail = (await (await fetch(`${gateway}/v1/payments/${payment.id}`, { headers: { authorization: `Bearer ${tenant.api_key}` } })).json()) as {
    attempts: { details: { payment_hash: string } }[];
  };
  const settle = await fetch(`${gateway}/hook/${tenant.id}/${providerId}`, {
    method: 'POST',
    headers: { 'x-mock-secret': 'mock-secret', 'content-type': 'application/json' },
    body: JSON.stringify({ lookup: detail.attempts[0].details.payment_hash }),
  });
  if (!settle.ok) throw new Error(`settle ${settle.status}`);
  const embedded = await newPayment('pages-3');
  const open = await newPayment('pages-2');
  const waitingByViewport = new Map<string, { id: string }>();
  for (const width of ['1280', '390']) waitingByViewport.set(width, await newPayment(`pages-wait-${width}`));

  const pages: [string, string, string, string?, string?][] = [
    ['landing', '/', 'h1', 'a.btn.primary'],
    ['guide', '/guide/', 'h1'],
    ['guide page', '/guide/webhooks', 'article.doc'],
    ['operator', '/operator/', 'h1'],
    ['legal', '/legal/terms', 'article.doc'],
    ['api reference', '/docs', '.op'],
    ['api reference slash', '/docs/', '.op'],
    ['pay page', `/pay/${open.id}`, 'button.method', 'button.method'],
    ['pay page slash', `/pay/${open.id}/`, 'button.method', 'button.method'],
    ['pay page lightning', 'WAITING', 'button.method', 'a.primary', 'button.method'],
    ['embed page', `/embed/${embedded.id}`, 'button.method', 'button.method'],
    ['embed page slash', `/embed/${embedded.id}/`, 'button.method', 'button.method'],
    ['pay page paid', `/pay/${payment.id}`, '.card'],
    ['receipt', `/receipt/${payment.id}`, '.receipt', '#print'],
    ['console login', '/console', 'input[type=email]', 'button[type=submit]'],
    ['console login slash', '/console/', 'input[type=email]', 'button[type=submit]'],
    ['console reset', '/console/reset', 'input[type=email]', 'button[type=submit]'],
    ['styleguide', '/console/styleguide', '.theme-panel'],
  ];

  const viewports: [string, BrowserContextOptions][] = [
    ['1280', { viewport: { width: 1280, height: 800 } }],
    ['390', { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true }],
  ];
  for (const [width, options] of viewports) {
  const ctx = await browser.newContext(options);
  const page = await ctx.newPage();
  const problems: string[] = [];
  page.on('pageerror', e => problems.push(`pageerror ${e.message}`));
  const signedOutProbe = '/console/api/me';
  let probed = false;
  page.on('console', m => {
    if (m.type() !== 'error' && m.type() !== 'warning') return;
    if (probed && m.text().includes('401')) return;
    problems.push(`${m.type()} ${m.text()}`);
  });
  page.on('requestfailed', req => {
    if (req.failure()?.errorText === 'net::ERR_ABORTED' && req.url().endsWith('/events')) return;
    problems.push(`failed ${req.url()}`);
  });
  page.on('response', resp => {
    if (resp.url().endsWith(signedOutProbe) && resp.status() === 401) {
      probed = true;
      return;
    }
    if (resp.status() >= 400) problems.push(`http ${resp.status()} ${resp.url()}`);
  });
  await page.addInitScript(() => {
    document.addEventListener('securitypolicyviolation', e => {
      console.error(`CSP violation ${e.violatedDirective} ${e.blockedURI}`);
    });
  });
  for (const [name, path, selector, cta, click] of pages) {
    problems.length = 0;
    probed = false;
    await page.goto(gateway + (path === 'WAITING' ? `/pay/${waitingByViewport.get(width)!.id}` : path));
    await page.waitForSelector(selector, { timeout: 10000 }).catch(async e => {
      console.log(name, page.url(), await page.innerText('body'), JSON.stringify(problems));
      throw e;
    });
    if (click) {
      await page.click(click);
      await page.waitForSelector('img.qr');
    }
    await page.waitForLoadState('networkidle');
    check(`${name} ${width} loads clean`, problems.length === 0, JSON.stringify(problems));
    const nominal = page.viewportSize()?.width ?? 0;
    const widest = await page.evaluate(limit => {
      const root = document.documentElement;
      const wide = [...document.querySelectorAll('body *')]
        .filter(e => e.getBoundingClientRect().right > limit + 1)
        .slice(0, 3)
        .map(e => `${e.tagName.toLowerCase()}.${e.className}`);
      return { scroll: root.scrollWidth, client: root.clientWidth, limit, wide };
    }, nominal);
    check(`${name} ${width} has no horizontal overflow`, widest.scroll <= widest.limit && widest.client <= widest.limit, JSON.stringify(widest));
    if (cta) {
      const box = await page.locator(cta).first().boundingBox();
      const inside = !!box && box.x >= 0 && box.x + box.width <= (page.viewportSize()?.width ?? 0);
      check(`${name} ${width} call to action fits the viewport`, inside, JSON.stringify(box));
    }
  }
  await ctx.close();
  }
} finally {
  await browser.close();
  child.kill();
}
if (failures.length) {
  console.error(`${failures.length} failed: ${failures.join(', ')}`);
  process.exit(1);
}
console.log('all pages loaded without console errors or CSP violations');
