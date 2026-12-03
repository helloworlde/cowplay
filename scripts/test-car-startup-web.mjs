// Browser authorization and phone selection races; synthetic identities only.
import assert from 'node:assert/strict';
import {start} from './lib/ui-browser.mjs';
import {startFixture} from './lib/ui-fixture.mjs';
import {confirmation} from './lib/confirmation-contract.mjs';

const service = await startFixture(), b = await start();
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
const A = '/org/bluez/hci0/dev_00_11_22_33_44_66';
const B = '/org/bluez/hci0/dev_00_11_22_33_44_77';
try {
  await b.viewport(800, 480);
  await b.call('Page.addScriptToEvaluateOnNewDocument', {source: `
    window.authChecked = false;
    window.tokenFrames = [];
    const nativeFetch = window.fetch;
    window.fetch = async (...args) => {
      if (args[0] === '/api/auth' && !args[1]?.body) {
        await new Promise(resolve => setTimeout(resolve, 1200));
        if (location.search.includes('network-failure')) throw new TypeError('synthetic offline');
        const response = await nativeFetch(...args);
        window.authChecked = true;
        return response;
      }
      return nativeFetch(...args);
    };
    function observe() {
      const layer = document.getElementById('token-layer');
      if (layer && !layer.hidden) tokenFrames.push({checked:authChecked, at:performance.now()});
      requestAnimationFrame(observe);
    }
    requestAnimationFrame(observe);
  `});
  const test = process.argv[2];
  if (!test || test === 'auth') {
    await service.fixture({mode:'no-video', auth:true, policyPatch:{stall_ms:60000}});
    await b.goto(service.origin + '/car?authorized-refresh');
    await b.wait(() => b.evaluate("document.querySelector('#c-title').textContent === '测试 iPhone'"), 'saved authorization resumes');
    assert.deepEqual(await b.evaluate('tokenFrames'), [], 'refresh must never paint a password dialog for an authorized browser');

    await service.fixture({auth:false});
    await b.goto(service.origin + '/car?authorization-required');
    await b.wait(() => b.evaluate("!document.querySelector('#token-layer').hidden"), 'unauthorized browser still needs access code');
    assert.equal(await b.evaluate('tokenFrames.some(frame => !frame.checked)'), false, 'the password dialog requires a confirmed authorization result');

    await b.goto(service.origin + '/car?network-failure');
    await b.wait(() => b.evaluate("document.body.innerText.includes('暂时连不上 CowPlay')"), 'network error stays visible');
    assert.deepEqual(await b.evaluate('tokenFrames'), [], 'network failure cannot be treated as a password requirement');

    await service.fixture({accessOpen:true});
    await b.goto(service.origin + '/car?open-access');
    await b.wait(() => b.evaluate("document.querySelector('#c-title').textContent === '测试 iPhone'"), 'open access enters automatically');
    assert.deepEqual(await b.evaluate('tokenFrames'), [], 'automatic open access must not flash the password dialog');
  }

  if (!test || test === 'phone') {
    await service.fixture({mode:'no-video', auth:true, stopped:false, phase:'Paired', device:A, currentPhone:B, clear:true, policyPatch:{stall_ms:60000}});
    await b.goto(service.origin + '/car?stale-pairing-name');
    await b.wait(() => b.evaluate("document.body.dataset.scene === 'connecting'"), 'active saved phone');
    assert.equal(await b.evaluate("document.querySelector('#c-title').textContent"), '另一部 iPhone', 'an old completed pairing cannot override the current phone');

    // Keep B current until the user's first explicit switch to A is accepted.
    await service.fixture({phase:'closed', device:null, stateHold:true, clear:true});
    await b.wait(async () => (await service.fixture({})).pendingStates > 0, 'old phone state is delayed');
    await b.evaluate("[...document.querySelectorAll('#c-body button')].find(e => e.textContent === '换一台 iPhone').click()");
    await b.wait(() => b.evaluate("[...document.querySelectorAll('.choice')].some(e => e.textContent.includes('测试 iPhone'))"), 'saved-phone chooser');
    // Choose A first to establish the old state without a reload.
    await service.fixture({stateHold:false, releaseState:'all'});
    await b.evaluate("[...document.querySelectorAll('.choice')].find(e => e.textContent.includes('测试 iPhone')).click()");
    await confirmation(b);
    await b.wait(async () => (await service.fixture({})).cmds.some(c => c.cmd === 'switchPhone' && c.id === A), 'first explicit target');
    await service.fixture({mode:'no-video', stateHold:true, switchPending:true, policyPatch:{stall_ms:1500}});
    await b.wait(async () => (await service.fixture({})).pendingStates > 0, 'old current-phone response is in flight');
    await b.evaluate("[...document.querySelectorAll('#c-body button')].find(e => e.textContent === '换一台 iPhone').click()");
    await b.wait(() => b.evaluate("[...document.querySelectorAll('.choice')].some(e => e.textContent.includes('另一部 iPhone'))"), 'second saved phone');
    await b.evaluate("[...document.querySelectorAll('.choice')].find(e => e.textContent.includes('另一部 iPhone')).click()");
    await confirmation(b);
    await b.wait(async () => (await service.fixture({})).cmds.some(c => c.cmd === 'switchPhone' && c.id === B), 'switch command accepted');
    await b.wait(() => b.evaluate("document.querySelector('#c-title').textContent === '另一部 iPhone'"), 'accepted target is named before polling returns');
    await service.fixture({releaseState:'all'});
    await delay(150);
    assert.equal(await b.evaluate("document.querySelector('#c-title').textContent"), '另一部 iPhone', 'a delayed old state cannot flash the previous name');
    assert.equal(await b.evaluate("document.querySelector('#c-eyebrow').textContent"), '正在连接', 'an accepted switch is not evidence of a new CarPlay session');
    await service.fixture({stateHold:false, releaseState:'all'});
    await delay(5000);
    assert.equal((await service.fixture({})).cmds.some(c => ['restartVideo','reconnect'].includes(c.cmd)), false, 'pending switch cannot start recovery against the old live phone');
    await service.fixture({link:{error:{step:'carplay',title:'合成切换未完成',hint:'请重试',ts_ms:Date.now()}}});
    await b.wait(() => b.evaluate("[...document.querySelectorAll('#c-body button')].some(e => e.textContent === '重新连接')"), 'pending target retry');
    await b.evaluate("[...document.querySelectorAll('#c-body button')].find(e => e.textContent === '重新连接').click()");
    await confirmation(b);
    await b.wait(async () => (await service.fixture({})).cmds.some(c => c.cmd === 'reconnect'), 'explicit retry is sent');
    assert.equal((await service.fixture({})).cmds.find(c => c.cmd === 'reconnect').id, B, 'retry follows the name shown, not the old live phone');
    await service.fixture({stateHold:false, releaseState:'all', mode:'connecting', selectedPhone:'/org/bluez/hci0/dev_00_11_22_33_44_88', handoff:true, link:{bluetooth:'active'}});
    await b.wait(() => b.evaluate("document.querySelector('#c-title').textContent === '离线 iPhone'"), 'another page can replace the pending choice before a session exists');

    await service.fixture({mode:'choose', selectedPhone:null, switchPending:false, handoff:false, link:{}, cmdFail:true, clear:true, policyPatch:{ask_timeout:1}});
    await b.goto(service.origin + '/car?automatic-choice-rejected');
    await b.wait(async () => (await service.fixture({})).cmds.some(c => c.cmd === 'connect'), 'automatic choice is rejected by the server');
    await delay(150);
    assert.equal(await b.evaluate('document.body.dataset.scene'), 'choose', 'failed automatic choice keeps the chooser instead of accepting a local target');
  }
  assert.deepEqual(b.errors, []);
  console.log(JSON.stringify({passed:true, synthetic:true, test:test ?? 'all', screenshot:await b.shot('car-startup-and-switch')}));
} finally { await b.close(); await service.close(); }
