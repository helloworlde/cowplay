// Full-page playback failures with synthetic video; no phone or device is used.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import ts from '../web/node_modules/typescript/lib/typescript.js';
import {start} from './lib/ui-browser.mjs';
import {startFixture} from './lib/ui-fixture.mjs';
import {confirmation} from './lib/confirmation-contract.mjs';

const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
const results = [];
async function scenario(name, mode, run) {
  const service = await startFixture(), b = await start();
  try {
    await b.viewport(1184, 706);
    await b.call('Page.addScriptToEvaluateOnNewDocument', {source: `
      window.videoMode = ${JSON.stringify(mode)}; window.drawMode = 'healthy';
      window.restoreOnRestart = false; window.messages = []; window.configurations = [];
      const send = WebSocket.prototype.send;
      WebSocket.prototype.send = function(data) {
        if (typeof data === 'string') messages.push(JSON.parse(data));
        return send.call(this, data);
      };
      const fetchOriginal = window.fetch;
      window.fetch = async (...args) => {
        const response = await fetchOriginal(...args);
        if (args[0] === '/api/cmd' && JSON.parse(args[1]?.body ?? '{}').cmd === 'restartVideo' && window.restoreOnRestart) window.videoMode = 'healthy';
        return response;
      };
      const pixels = new OffscreenCanvas(1116, 706); pixels.getContext('2d').fillRect(0, 0, 1116, 706);
      window.VideoDecoder = class {
        state = 'unconfigured'; decodeQueueSize = 0;
        constructor(init) { this.init = init; }
        configure(config) {
          this.state = 'configured'; configurations.push(config);
          if (window.videoMode === 'unsupported') queueMicrotask(() => {
            if (this.state === 'configured') { this.state = 'closed'; this.init.error(new DOMException('Synthetic unsupported codec', 'NotSupportedError')); }
          });
        }
        close() { this.state = 'closed'; }
        decode(chunk) {
          if (window.videoMode === 'no-output' || window.videoMode === 'unsupported') return;
          if (window.videoMode === 'hold-output') {
            window.releaseVideo = () => this.init.output(new VideoFrame(pixels, {timestamp: chunk.timestamp}));
            return;
          }
          setTimeout(() => { if (this.state === 'configured') this.init.output(new VideoFrame(pixels, {timestamp: chunk.timestamp})); }, 0);
        }
        static async isConfigSupported(config) { return {supported: true, config}; }
      };
      const context = HTMLCanvasElement.prototype.getContext, draw = CanvasRenderingContext2D.prototype.drawImage;
      HTMLCanvasElement.prototype.getContext = function(...args) {
        return this.id === 'screen' && window.drawMode === 'null' ? null : context.apply(this, args);
      };
      CanvasRenderingContext2D.prototype.drawImage = function(...args) {
        if (this.canvas.id === 'screen' && window.drawMode === 'throw') throw new DOMException('Synthetic paint failure', 'InvalidStateError');
        return draw.apply(this, args);
      };
    `});
    await service.fixture({mode: 'session', auth: true, stopped: false, policyPatch: {stall_ms: 1500}});
    await run(b, service);
    assert.deepEqual(b.errors, [], 'failures must reach the app, not escape its output callback');
    results.push({name, status: 'passed'});
  } catch (error) {
    results.push({name, status: 'failed', error: error.message});
  } finally { await b.close(); await service.close(); }
}
const painted = b => b.wait(() => b.evaluate("document.body.dataset.view === 'session' && document.querySelector('#cover').hidden"), 'successful first-frame drawing');
const keys = b => b.evaluate("messages.filter(m => m.type === 'keyframe').length");

await scenario('socket loss retires the decoder before its first paint', 'hold-output', async (b, service) => {
  await b.goto(service.origin + '/car?retired-first-frame');
  await b.wait(() => b.evaluate("!!window.releaseVideo"), 'first decoder has a pending frame');
  await service.fixture({rejectWS: true});
  await b.wait(async () => (await service.fixture({})).wsAttempts > 1, 'lost channel attempts to reconnect');
  await b.evaluate("window.releaseVideo()");
  await b.evaluate("new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))");
  assert.equal(await b.evaluate("document.body.dataset.view"), 'connect', 'a retired channel cannot draw a late first frame');
});

await scenario('video rebuild disables input until the new decoder paints', 'healthy', async (b, service) => {
  await b.goto(service.origin + '/car?rebuild-painted');
  await painted(b);
  await service.fixture({paused: true, wsText: {type: 'video-restart'}});
  await b.wait(() => b.evaluate("!document.querySelector('#freeze').hidden"), 'last picture frozen');
  assert.equal(await b.evaluate("document.querySelector('#screen').inert"), true, 'frozen image cannot operate CarPlay');
  const renders = await b.evaluate("messages.filter(m => m.type === 'display' && m.state === 'rendered').length");
  await service.fixture({paused:false,resumeVideo:true});
  await b.wait(() => b.evaluate(`document.querySelector('#freeze').hidden && !document.querySelector('#screen').inert && messages.filter(m => m.type === 'display' && m.state === 'rendered').length > ${renders}`), 'new paint enables input and removes the frozen image');
});

await scenario('first frame escalates to video rebuild and recovers', 'no-output', async (b, service) => {
  await b.call('Page.addScriptToEvaluateOnNewDocument', {source: 'window.restoreOnRestart = true;'});
  await b.goto(service.origin + '/car?first-frame-recovery');
  await painted(b);
  const cmds = (await service.fixture({})).cmds;
  assert.deepEqual(cmds.map(c => c.cmd), ['restartVideo']);
  assert.equal(await keys(b), 1);
  await delay(1800);
  assert.deepEqual((await service.fixture({})).cmds, cmds, 'successful drawing ends the recovery budget');
});
await scenario('first-frame recovery exhausts once and a manual retry recovers', 'no-output', async (b, service) => {
  await b.goto(service.origin + '/car?first-frame-bounded');
  await b.wait(() => b.evaluate("document.querySelector('#c-lead').textContent.includes('自动恢复未成功')"), 'bounded first-frame failure');
  assert.deepEqual((await service.fixture({})).cmds.map(c => c.cmd), ['restartVideo', 'reconnect']);
  assert.equal(await keys(b), 1);
  await delay(1800);
  assert.deepEqual((await service.fixture({})).cmds.map(c => c.cmd), ['restartVideo', 'reconnect']);
  await service.fixture({sessionReset: true});
  await service.fixture({paused: false, resumeVideo: true});
  await delay(1800);
  assert.deepEqual((await service.fixture({})).cmds.map(c => c.cmd), ['restartVideo', 'reconnect'], 'automatic session replacement must not renew an exhausted budget');
  assert.equal(await keys(b), 1);
  await b.evaluate("[...document.querySelectorAll('#c-body button')].find(e => e.textContent === '重新连接').click()");
  await confirmation(b);
  await b.evaluate("window.videoMode = 'healthy'");
  await painted(b);
  assert.equal((await service.fixture({})).cmds.at(-1).cmd, 'reconnect');
});
await scenario('manual stop cancels first-frame recovery', 'no-output', async (b, service) => {
  await b.goto(service.origin + '/car?first-frame-stop');
  await b.wait(async () => await keys(b) === 1, 'first recovery step');
  await b.evaluate("[...document.querySelectorAll('#c-body button')].find(e => e.textContent === '停止连接').click()");
  await confirmation(b);
  await b.wait(() => b.evaluate("document.body.dataset.scene === 'stopped'"), 'acknowledged stop');
  const stopped = (await service.fixture({})).cmds;
  assert.deepEqual(stopped.map(c => c.cmd), ['disconnect']);
  await delay(3300);
  assert.deepEqual((await service.fixture({})).cmds, stopped);
  assert.equal(await keys(b), 1);
});
await scenario('settings switch starts a fresh first-frame budget', 'no-output', async (b, service) => {
  await b.goto(service.origin + '/car?review-switch-budget');
  await b.wait(() => b.evaluate("document.querySelector('#c-lead').textContent.includes('自动恢复未成功')"), 'first budget exhausted');
  const before={commands:(await service.fixture({})).cmds.map(c=>c.cmd),keys:await keys(b)};
  await b.evaluate("location.hash = 'settings/phones'");
  await b.wait(() => b.evaluate("[...document.querySelectorAll('#s-pane .row')].some(e=>e.textContent.includes('另一部 iPhone')&&e.querySelector('.tint'))"),'other phone in settings');
  await b.evaluate("[...document.querySelectorAll('#s-pane .row')].find(e=>e.textContent.includes('另一部 iPhone')).querySelector('.tint').click()");
  await confirmation(b);
  await b.wait(async () => (await service.fixture({})).cmds.some(c=>c.cmd==='switchPhone'),'switch acknowledged');
  const configs=await b.evaluate('configurations.length');
  await service.fixture({wsText:{type:'session-reset'}});
  await service.fixture({resumeVideo:true});
  await b.wait(() => b.evaluate('configurations.length>'+configs),'new phone video config');
  await delay(3800);
  const after={commands:(await service.fixture({})).cmds.map(c=>c.cmd),keys:await keys(b),lead:await b.evaluate("document.querySelector('#c-lead').textContent")};
  assert.ok(after.keys > before.keys,'explicit settings switch must give the new phone its keyframe recovery attempt');
});
for (const mode of ['throw', 'null']) await scenario('paint ' + mode + ' never reports false drawing and recovers', 'healthy', async (b, service) => {
  await b.call('Page.addScriptToEvaluateOnNewDocument', {source: `window.drawMode = ${JSON.stringify(mode)};`});
  await b.goto(service.origin + '/car?paint-' + mode);
  await b.wait(() => b.evaluate("messages.some(m => m.type === 'metrics')"), 'failure measurements');
  const report = await b.evaluate("messages.filter(m => m.type === 'metrics').at(-1).report");
  assert.equal(report.decoded, 0);
  assert.equal(report.width, undefined);
  assert.equal(report.height, undefined);
  assert.equal(await b.evaluate("messages.some(m => m.type === 'display' && m.state === 'rendered')"), false);
  assert.equal(await b.evaluate("messages.some(m => m.type === 'display' && m.state === 'error')"), true);
  await b.evaluate("window.drawMode = 'healthy'");
  await painted(b);
});
await scenario('unsupported H264 stops retrying the same configuration', 'unsupported', async (b, service) => {
  await b.goto(service.origin + '/car?unsupported-codec');
  await b.wait(() => b.evaluate("messages.some(m => m.type === 'display' && m.state === 'error')"), 'unsupported codec report');
  await delay(3300);
  assert.equal(await b.evaluate('configurations.length'), 2, 'one hardware attempt and one no-preference attempt');
  assert.equal(await keys(b), 0, 'an IDR cannot add missing codec support');
  assert.deepEqual((await service.fixture({})).cmds, []);
  await b.evaluate("window.videoMode = 'healthy'");
  await service.fixture({videoSize: {width: 1280, height: 720}, resumeVideo: true});
  await painted(b);
});
await scenario('unsupported codec replaces active first-frame recovery', 'no-output', async (b, service) => {
  await b.goto(service.origin + '/car?review-unsupported-after-stall');
  await b.wait(async () => await keys(b) === 1,'first keyframe recovery attempt');
  await b.evaluate("window.videoMode = 'unsupported'");
  await service.fixture({wsText:{type:'video-restart'}});
  await service.fixture({resumeVideo:true});
  await b.wait(() => b.evaluate("messages.some(m=>m.type==='display'&&m.state==='error')"),'permanent failure report');
  await delay(3300);
  const state={commands:(await service.fixture({})).cmds.map(c=>c.cmd),keys:await keys(b),lead:await b.evaluate("document.querySelector('#c-lead').textContent")};
  assert.match(state.lead,/NotSupportedError|无法解码|不支持/,'permanent codec failure must replace the old active-recovery message');
  assert.doesNotMatch(state.lead,/首帧自动恢复中/);
  assert.deepEqual(state.commands,[]);assert.equal(state.keys,1);
});
await scenario('missing audio decoder distinguishes trusted and insecure contexts', 'healthy', async (b, service) => {
  const compile = s => ts.transpileModule(s, {compilerOptions: {target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ES2022}}).outputText;
  const url = text => 'data:text/javascript;base64,' + Buffer.from(text).toString('base64');
  const protocol = url(compile(fs.readFileSync(new URL('../web/src/protocol.ts', import.meta.url), 'utf8')));
  const audio = url(compile(fs.readFileSync(new URL('../web/src/audio.ts', import.meta.url), 'utf8')).replaceAll("'./protocol'", JSON.stringify(protocol)));
  await b.goto(service.origin + '/car?audio-capability');
  const result = await b.evaluate(`(async () => {
    const {AudioEngine} = await import(${JSON.stringify(audio)}); window.AudioDecoder = undefined;
    const config = {streamType: 102, codec: 1, sampleRate: 48000, channels: 2, name: 'synthetic', description: new Uint8Array()};
    const errors = []; const player = new AudioEngine(m => errors.push(m));
    player.handleConfig(config); player.stopAll();
    const secure = isSecureContext; Object.defineProperty(window, 'isSecureContext', {value: false, configurable: true});
    player.handleConfig(config); player.stopAll(); await player.context.close();
    return {secure, errors};
  })()`);
  assert.equal(result.secure, true);
  assert.match(result.errors[0], /未提供.*AudioDecoder/);
  assert.doesNotMatch(result.errors[0], /HTTPS|secure context/);
  assert.match(result.errors[1], /HTTPS/);
});
console.log(JSON.stringify({synthetic: true, results}, null, 2));
assert.equal(results.filter(r => r.status === 'failed').length, 0, 'playback failure regressions');
