// Replays fractional CSS viewport dimensions; the service and phone remain synthetic.
import assert from 'node:assert/strict';
import {start} from './lib/ui-browser.mjs';
import {startFixture} from './lib/ui-fixture.mjs';
const service = await startFixture(), b = await start();
try {
  await b.viewport(1184, 706);
  await b.call('Page.addScriptToEvaluateOnNewDocument', {source: `
    Object.defineProperty(window.visualViewport, 'height', {get: () => 706.25});
    window.viewerMessages = [];
    const originalSend = WebSocket.prototype.send;
    WebSocket.prototype.send = function(data) {
      if (typeof data === 'string') window.viewerMessages.push(JSON.parse(data));
      return originalSend.call(this, data);
    };
  `});
  await service.fixture({mode: 'connecting', auth: true, stopped: false});
  await b.goto(service.origin + '/car?fractional-viewport');
  await b.wait(() => b.evaluate('window.viewerMessages?.some(m => m.window)'), 'viewer hello');
  const hello = await b.evaluate('window.viewerMessages.find(m => m.window)');
  assert.deepEqual(hello.window, {w: 1184, h: 706, dpr: 1, rw: 1116, rh: 706});
  await b.wait(() => b.evaluate("window.viewerMessages.some(m => m.type === 'caps')"), 'accepted viewer reports capabilities');
  const caps = await b.evaluate("window.viewerMessages.find(m => m.type === 'caps').caps");
  assert.equal(caps.visual_height, 706.25, 'diagnostics retain the original fractional height');
  assert.equal(caps.secure, true);
  await service.fixture({wsText: {type: 'error', code: 'INVALID_HELLO', message: '连接初始化数据无效。'}});
  await b.wait(() => b.evaluate("document.querySelector('#c-lead').textContent.includes('INVALID_HELLO')"), 'specific handshake error is visible');
  const handshakeScreenshot = await b.shot('viewer-fractional-handshake-error');
  await b.call('Page.addScriptToEvaluateOnNewDocument', {source: 'window.VideoDecoder = undefined;'});
  await service.fixture({mode: 'session'});
  await b.goto(service.origin + '/car?missing-webcodecs');
  await b.wait(() => b.evaluate("document.querySelector('#c-lead').textContent.includes('does not expose WebCodecs VideoDecoder')"), 'missing codec API is explained before the first frame');
  const decoderError = await b.evaluate("window.viewerMessages.find(m => m.type === 'display' && m.state === 'error')");
  assert.equal(decoderError.error.webcodecs, false);
  assert.equal(await b.evaluate('isSecureContext'), true, 'a missing codec API must not be reported as untrusted HTTPS');
  assert.deepEqual(b.errors, []);
  console.log(JSON.stringify({passed: true, synthetic: true, hello, caps, decoderError, screenshots: [handshakeScreenshot, await b.shot('viewer-missing-webcodecs')]}));
} finally { await b.close(); await service.close(); }
