// drives the LAN PDS's authorize page headless, so /callback can be
// exercised without a human. needs playwright with chromium on this box
// (`npx playwright install chromium`); not a dependency of lan/.
//
//   AUTH=https://auth.fojo.lan HANDLE=joanna.fojo.lan PASS=joanna-pass PORT=4444 \
//   node tools/oauth-drive.cjs
//
// to drive a login someone else started (`fojo-helper login --no-browser`
// prints one), pass the whole thing as URL=…; CHROME=/path/to/chrome uses
// an installed browser instead of playwright's own chromium.
//
// something must be listening on 127.0.0.1:$PORT to receive the ticket
// (fojo-helper login does; so does `python3 -m http.server 4444`).
const { chromium } = require('playwright');
const env = (k, d) => process.env[k] ?? d;
const auth = env('AUTH', 'https://auth.fojo.lan');
const handle = env('HANDLE', 'joanna.fojo.lan');
const pass = env('PASS', 'joanna-pass');
const port = env('PORT', '4444');
const start = env('URL', `${auth}/login?handle=${handle}&port=${port}&state=drive`);
const chrome = process.env.CHROME;
(async () => {
  const b = await chromium.launch({ args: ['--no-proxy-server'], ...(chrome ? { executablePath: chrome } : {}) });
  const ctx = await b.newContext({ ignoreHTTPSErrors: true }); // the mkcert CA is not in chromium's store
  const p = await ctx.newPage();
  await p.goto(start, { waitUntil: 'networkidle' });
  console.log('authorize:', p.url());
  // the PDS pre-fills (readonly) the identifier from the login hint
  await p.locator('input[type=password]').first().fill(pass);
  await p.keyboard.press('Enter');
  await p.waitForLoadState('networkidle');
  console.log('after sign-in:', p.url());
  const accept = p.getByRole('button', { name: /accept|authorize|allow|continue/i }).first();
  const landed = p.waitForURL(/127\.0\.0\.1/, { timeout: 20000 }).then(() => p.url()).catch(() => null);
  await accept.click({ noWaitAfter: true }).catch(() => {});
  const url = await landed;
  if (!url) { console.error('no redirect to the helper port'); await p.screenshot({ path: 'oauth-drive-fail.png' }); process.exit(1); }
  console.log('ticket delivered to:', url.replace(/ticket=[^&]+/, 'ticket=…'));
  await b.close();
})().catch((e) => { console.error(e.message); process.exit(1); });
