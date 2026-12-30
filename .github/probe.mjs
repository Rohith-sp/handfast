// Temporary: shows what a browser reports about a download that is refused.
import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync } from 'node:fs';
import http from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const server = http.createServer((request, response) => {
  if (request.url === '/file') response.writeHead(200, { 'content-type': 'text/html', 'content-disposition': 'attachment; filename=evil.bin' }).end('x');
  else response.writeHead(200, { 'content-type': 'text/html' }).end('<a href="/file">file</a>');
}).listen(0, '127.0.0.1');
await new Promise(done => server.on('listening', done));
const site = `http://127.0.0.1:${server.address().port}`;
const program = [process.env.PROBE_BROWSER, 'C:/Program Files/Google/Chrome/Application/chrome.exe', 'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe', '/usr/bin/chromium-browser'].find(path => path && existsSync(path));
const wait = time => new Promise(done => setTimeout(done, time));

for (const context of [false, true]) {
  const browser = spawn(program, ['--headless=new', '--remote-debugging-port=0', '--user-data-dir=' + mkdtempSync(join(tmpdir(), 'probe')), 'about:blank']);
  const address = await new Promise(done => browser.stderr.on('data', data => { const found = /ws:\S+/.exec(data); if (found) done(found[0]); }));
  const socket = new WebSocket(address), open = {}; let id = 0;
  await new Promise(done => { socket.onopen = done; });
  const seen = [];
  socket.onmessage = ({ data }) => {
    const message = JSON.parse(data);
    if (message.id) return open[message.id](message.result ?? message);
    if (/download|loadingFailed|responseReceived$|frame|dialog/i.test(message.method)) seen.push(`${message.sessionId ? 'page' : 'browser'} ${message.method} ${JSON.stringify(message.params).slice(0, 330)}`);
  };
  const send = (method, params = {}, sessionId) => new Promise(done => { open[++id] = done; socket.send(JSON.stringify({ id, method, params, sessionId })); });
  console.log('\n==', (await send('Browser.getVersion')).product, context ? 'with the context named' : 'as handfast does it');
  const target = (await send('Target.getTargets')).targetInfos.find(one => one.type === 'page');
  console.log('deny:', JSON.stringify(await send('Browser.setDownloadBehavior', { behavior: 'deny', eventsEnabled: true, ...(context && { browserContextId: target.browserContextId }) })));
  const { sessionId } = await send('Target.attachToTarget', { targetId: target.targetId, flatten: true });
  for (const part of ['Page', 'Network', 'Runtime']) await send(part + '.enable', {}, sessionId);
  await send('Page.navigate', { url: site }, sessionId); await wait(1500); seen.length = 0;
  await send('Runtime.evaluate', { expression: 'document.querySelector("a").click()', userGesture: true }, sessionId);
  await wait(3000); console.log(seen.join('\n'));
  const started = Date.now(), ended = new Promise(done => browser.on('exit', done));
  send('Browser.close'); await Promise.race([ended, wait(12000)]); console.log('closed after', Date.now() - started, 'ms');
  browser.kill();
}
server.close(); process.exit();
