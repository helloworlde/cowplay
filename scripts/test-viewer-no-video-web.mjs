// Authenticated iPhone that never establishes a video stream; all media and identities are synthetic.
import assert from 'node:assert/strict';
import {start} from './lib/ui-browser.mjs';
import {startFixture} from './lib/ui-fixture.mjs';
import {confirmation} from './lib/confirmation-contract.mjs';
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
const service = await startFixture(), b = await start();
try {
  await b.viewport(1184, 706);
  await b.call('Page.addScriptToEvaluateOnNewDocument', {source: `
    window.messages = [];
    const original = WebSocket.prototype.send;
    WebSocket.prototype.send = function(data) {
      if (typeof data === 'string') messages.push(JSON.parse(data));
      return original.call(this, data);
    };
    // Fresh responses remain fresh when the receiver's wall clock differs from the screen.
    const fetchOriginal = window.fetch;
    window.fetch = async (...args) => {
      const response = await fetchOriginal(...args);
      if (args[0] !== '/api/state' || !response.ok) return response;
      const state = await response.json(); state.now_ms -= 60_000;
      return new Response(JSON.stringify(state), {headers:{'Content-Type':'application/json'}});
    };
    const pixels = new OffscreenCanvas(1116, 706);
    pixels.getContext('2d').fillRect(0, 0, 1116, 706);
    window.VideoDecoder = class {
      state = 'unconfigured'; decodeQueueSize = 0;
      constructor(init) { this.init = init; }
      configure() { this.state = 'configured'; }
      close() { this.state = 'closed'; }
      decode(chunk) {
        setTimeout(() => { if (this.state === 'configured') this.init.output(new VideoFrame(pixels, {timestamp: chunk.timestamp})); }, 0);
      }
      static async isConfigSupported(config) { return {supported: true, config}; }
    };
  `});
  await service.fixture({mode:'no-video', auth:true, stopped:false, policyPatch:{stall_ms:1500}, link:{carplay:'active'}});
  await b.goto(service.origin + '/car?no-video');
  await b.wait(() => b.evaluate("document.querySelector('#c-title').textContent === '测试 iPhone'"), 'phone handshake in progress');
  await delay(3500);
  assert.deepEqual((await service.fixture({})).cmds, [], 'verified control alone must not interrupt authentication');
  assert.equal(await b.evaluate("messages.some(m => m.type === 'keyframe')"), false);
  const reads=(await service.fixture({link:{carplay:'ok'}, handoff:true})).stateReads;
  await b.wait(async () => (await service.fixture({})).stateReads > reads, 'planned handoff state received');
  await delay(3500);
  assert.deepEqual((await service.fixture({})).cmds, [], 'a planned handoff cannot start competing video recovery');
  assert.equal(await b.evaluate("messages.some(m => m.type === 'keyframe')"), false, 'handoff pauses the first-video recovery clock');
  await service.fixture({handoff:false});
  await b.wait(() => b.evaluate("document.querySelector('#c-lead').textContent.includes('自动恢复未成功')"), 'bounded recovery without a video configuration');
  const cmds = (await service.fixture({})).cmds;
  assert.deepEqual(cmds.map(c => c.cmd), ['restartVideo', 'reconnect']);
  assert.equal(await b.evaluate("messages.filter(m => m.type === 'keyframe').length"), 1);
  assert.equal(await b.evaluate("messages.some(m => m.type === 'display' && m.state === 'rendered')"), false);
  assert.match(await b.evaluate("document.querySelector('#c-lead').textContent"), /未发送视频/);
  const exhausted = await b.shot('no-video-bounded-failure');
  await service.fixture({sessionReset:true});
  await delay(2000);
  assert.deepEqual((await service.fixture({})).cmds, cmds, 'session reset must not renew an exhausted budget');
  await service.fixture({mode:'session', paused:false});
  await b.wait(() => b.evaluate("document.body.dataset.view === 'session' && document.querySelector('#cover').hidden"), 'late video still paints after budget exhaustion');
  const recovered = await b.shot('no-video-late-first-frame');
  await delay(1800);
  assert.deepEqual((await service.fixture({})).cmds, cmds, 'drawing ends the failed recovery');
  await service.fixture({mode:'video-stopped', paused:true, wsText:{type:'video-stop'}, clear:true});
  await delay(5500);
  assert.deepEqual((await service.fixture({})).cmds, [], 'iPhone video pause must not initiate a reconnect');

  await service.fixture({mode:'no-video', paused:false, clear:true});
  await b.goto(service.origin + '/car?no-video-stop');
  await b.wait(() => b.evaluate("messages.some(m => m.type === 'keyframe')"), 'first no-video recovery step');
  await b.evaluate("[...document.querySelectorAll('#c-body button')].find(e => e.textContent === '停止连接').click()");
  await confirmation(b);
  await b.wait(() => b.evaluate("document.body.dataset.scene === 'stopped'"), 'acknowledged stop');
  const stopped = (await service.fixture({})).cmds;
  await delay(3300);
  assert.deepEqual((await service.fixture({})).cmds, stopped, 'manual stop must cancel no-video recovery');
  assert.equal(stopped.at(-1).cmd, 'disconnect');

  await service.fixture({mode:'no-video', stopped:false, currentPhone:'/org/bluez/hci0/dev_00_11_22_33_44_66', clear:true});
  await b.goto(service.origin + '/car?no-video-switch');
  await b.wait(() => b.evaluate("messages.some(m => m.type === 'keyframe')"), 'old phone recovery starts');
  await b.evaluate("[...document.querySelectorAll('#c-body button')].find(e => e.textContent === '换一台 iPhone').click()");
  await b.wait(() => b.evaluate("[...document.querySelectorAll('.choice')].some(e => e.textContent.includes('另一部 iPhone'))"), 'choose saved iPhone');
  await b.evaluate("[...document.querySelectorAll('.choice')].find(e => e.textContent.includes('另一部 iPhone')).click()");
  await confirmation(b);
  await b.wait(async () => (await service.fixture({})).cmds.some(c => c.cmd === 'switchPhone'), 'explicit phone switch');
  await service.fixture({mode:'no-video', sessionReset:true});
  await b.wait(() => b.evaluate("messages.filter(m => m.type === 'keyframe').length >= 2"), 'new phone receives a fresh recovery budget');
  assert.equal((await service.fixture({})).cmds.find(c => c.cmd === 'switchPhone').id, '/org/bluez/hci0/dev_00_11_22_33_44_77');
  await service.fixture({auth:false});
  await b.wait(() => b.evaluate("!document.querySelector('#token-layer').hidden"), 'authorization revoked');
  const revoked = (await service.fixture({})).cmds;
  await delay(3300);
  assert.deepEqual((await service.fixture({})).cmds, revoked, 'authorization loss cancels recovery');
  assert.deepEqual(b.errors, []);
  console.log(JSON.stringify({passed:true, synthetic:true, checks:['handshake-keeps-its-budget','planned-handoff-pauses-recovery','clock-offset-keeps-recovery','no-config-bounded-recovery','session-reset-keeps-budget','late-video-paints','phone-video-pause-keeps-session','stop-cancels-recovery','phone-switch-renews-budget','revocation-cancels-recovery'], screenshots:[exhausted,recovered]}));
} finally { await b.close(); await service.close(); }
