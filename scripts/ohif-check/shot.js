const { chromium } = require('playwright');
(async () => {
  const b = await chromium.launch({ args: ['--use-gl=swiftshader', '--enable-unsafe-swiftshader'] });
  const p = await b.newPage({ viewport: { width: 1400, height: 900 } });
  const errors = [];
  p.on('console', m => { if (m.type() === 'error') errors.push(m.text().slice(0, 300)); });
  p.on('pageerror', e => errors.push('pageerror: ' + e.message.slice(0, 300)));
  await p.goto('http://127.0.0.1:8099/', { waitUntil: 'networkidle', timeout: 120000 });
  await p.waitForTimeout(3000);
  await p.screenshot({ path: 'list.png' });
  const study = process.argv[2];
  await p.goto(`http://127.0.0.1:8099/viewer?StudyInstanceUIDs=${study}`, { waitUntil: 'networkidle', timeout: 180000 });
  await p.waitForTimeout(15000);
  await p.screenshot({ path: 'viewer.png' });
  console.log(errors.slice(0, 15).join('\n'));
  await b.close();
})();
