// Headless test for index.html: loads it in Chromium, runs the proof, asserts frames flowed.
// Usage: node run.js            (expects `npm i playwright` and a chromium available)
// In this repo's cloud lab, Chromium is preinstalled; from elsewhere: npx playwright install chromium
const { chromium } = require('playwright');
const path = require('path');

(async () => {
  const browser = await chromium.launch({
    args: ['--no-sandbox', '--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream',
           '--autoplay-policy=no-user-gesture-required'],
  });
  const page = await browser.newPage();
  page.on('console', m => console.log('[page]', m.text()));
  const url = 'file://' + path.resolve(__dirname, 'index.html') + '?auto';
  await page.goto(url);
  const result = await page.waitForFunction('window.__harmonium_result', null, { timeout: 15000 })
    .then(h => h.jsonValue());
  await browser.close();
  console.log('RESULT', JSON.stringify(result));
  if (!result.verdict) { console.error('FAIL: not enough frames flowed'); process.exit(1); }
  console.log('PASS: E2E encrypted frames flowed through the app\u2019s Opus channel');
})().catch(e => { console.error(e); process.exit(1); });
