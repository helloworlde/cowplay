// Deterministic tests of the actual media classes; browser/device acceptance is separate.
import fs from 'node:fs';
import vm from 'node:vm';
import assert from 'node:assert/strict';
import {createRequire} from 'node:module';
const require = createRequire(import.meta.url);
const ts = require('../web/node_modules/typescript');
const starts = [], decoders = [];
class Context {
  currentTime = 0; state = 'running'; destination = {};
  async resume() {}
  createGain() { return {gain: {value: 1}, connect() {}, disconnect() {}}; }
  createBuffer(channels, frames, rate) { return {duration: frames / rate, copyToChannel() {}}; }
  createBufferSource() { return {connect() {}, disconnect() {}, stop() {}, start(at) { starts.push(at); }}; }
}
class Decoder {
  state = 'unconfigured'; decodeQueueSize = 0;
  constructor(init) { this.init = init; decoders.push(this); }
  static async isConfigSupported(config) { return {supported: true, config}; }
  configure(config) { this.config = config; this.state = 'configured'; }
  close() { this.state = 'closed'; }
}
function load(name) {
  const exports = {};
  const code = ts.transpileModule(fs.readFileSync(new URL(`../web/src/${name}.ts`, import.meta.url), 'utf8'), {
    compilerOptions: {module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022},
  }).outputText;
  vm.runInNewContext(code, {exports, require: () => ({AudioCodec: {Lpcm: 3, AacLc: 1, Opus: 2}, VideoCodec: {H264: 1, H265: 2}, annexBToAvcc: x => x}),
    AudioContext: Context, VideoDecoder: Decoder, window: {setTimeout: () => 1, clearTimeout() {}}, performance, Uint8Array, DataView, Map, Set, Number, Math, Error, Float32Array});
  return exports;
}
const failures = [];
async function check(name, run) { try { await run(); console.log(`PASS ${name}`); } catch (error) { failures.push(name); console.error(`FAIL ${name}: ${error.message}`); } }
const {AudioEngine} = load('audio');
await check('RTP gaps retain their duration', async () => {
  starts.length = 0;
  const audio = new AudioEngine(() => {}); await audio.unlock();
  audio.handleConfig({streamType: 100, codec: 3, sampleRate: 8000, channels: 1, name: 'default', description: new Uint8Array()});
  for (const timestampUs of [0, 40000]) audio.handlePacket({streamType: 100, timestampUs, data: new Uint8Array(320)});
  assert.ok(Math.abs(starts[1] - starts[0] - 0.04) < 1e-6, `start times: ${starts}`);
  audio.stopAll();
});
await check('HEVC fallback removes hardware preference and reports the request truthfully', async () => {
  const {VideoPlayer} = load('video');
  const player = new VideoPlayer({width: 2, height: 2, getContext: () => ({clearRect() {}})}, () => {}, () => {}, () => {});
  await player.configureAsync({codec: 2, streamType: 110, width: 2, height: 2, codecData: new Uint8Array([1,1,96,0,0,0,176,0,0,0,0,0,120,0,0,0,0,0,0,0,0,255,0])});
  const initial = decoders.at(-1); initial.close(); initial.init.error(new Error('synthetic hardware failure'));
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(decoders.at(-1).config.hardwareAcceleration, 'no-preference');
  assert.ok(!player.stats().decoder.includes('软件'), 'no-preference cannot establish software decoding');
  player.close();
});
if (failures.length) process.exitCode = 1;
