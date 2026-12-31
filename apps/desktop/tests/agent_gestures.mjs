// Optional human input for verify_agent_trial.swift. The browser and profile
// belong to this test. Chromium receives mouse events over a private pipe.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as wait } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';

const dir = process.argv[2];
const browser = spawn(process.env.OVP_TEST_CHROME, [
  '--headless', '--remote-debugging-pipe', '--disable-background-networking',
  '--no-first-run', '--no-default-browser-check', '--disable-extensions',
  '--disable-sync', '--disable-gpu', '--window-size=1280,820',
  '--user-data-dir=' + join(dir, 'profile'), 'about:blank',
], { stdio: ['ignore', 'ignore', 'ignore', 'pipe', 'pipe'] });
const exited = once(browser, 'exit');

// Only one command is in flight. Ignore unrelated browser notifications.
let serial = 0;
let sessionId;
let reply;
let buffer = '';
browser.stdio[4].setEncoding('utf8').on('data', chunk => {
  // The DevTools pipe separates JSON messages with NUL.
  const frames = (buffer + chunk).split('\0');
  buffer = frames.pop();
  for (const frame of frames) {
    if (frame) reply?.(JSON.parse(frame));
  }
});
function send(method, params = {}) {
  const id = ++serial;
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(Error('Chrome timeout at ' + method)), 5000);
    reply = message => {
      if (message.id !== id) return;
      clearTimeout(timer);
      reply = undefined;
      if (message.error) reject(Error(message.error.message));
      else resolve(message.result);
    };
    browser.stdio[3].write(JSON.stringify({ id, method, params, sessionId }) + '\0');
  });
}

async function page(expression) {
  const reply = await send('Runtime.evaluate', { expression, returnByValue: true });
  if (reply.exceptionDetails) throw Error(reply.exceptionDetails.exception?.description ?? expression);
  return reply.result.value;
}
async function until(expression) {
  for (let i = 0; i < 150; i++) {
    if (await page(expression)) return;
    await wait(20);
  }
  throw Error('Timeline did not reach ' + expression);
}
function mouse(type, x, y, held) {
  const move = type === 'mouseMoved';
  return send('Input.dispatchMouseEvent', { type, x, y, pointerType: 'mouse',
    button: move && !held ? 'none' : 'left', buttons: held ? 1 : 0, clickCount: move ? 0 : 1 });
}

let drag;
async function perform({ command, clip, project }) {
  const show = () => page('trial.display(' + JSON.stringify(project) + ',' + JSON.stringify(clip) + ')');
  if (command === 'begin') {
    assert.equal(drag, undefined);
    const { x, y } = await show();
    const target = x + (clip === 'opening' ? 16 : 52);
    drag = { x: target, y, clip, revision: project.revision };
    await mouse('mouseMoved', x, y, false);
    await mouse('mousePressed', x, y, true);
    await mouse('mouseMoved', target, y, true);
  } else if (command === 'drop') {
    assert.equal(clip, drag.clip);
    if (project.revision !== drag.revision) {
      await show();
      console.error('Timeline received r%d while dragging %s from r%d', project.revision, clip, drag.revision);
    }
    await mouse('mouseReleased', drag.x, drag.y, false);
  } else {
    assert.equal(command, 'end');
    assert.equal(clip, drag.clip);
    await page('trial.saved()');
    assert.deepEqual(await page('trial.captures.splice(0)'), [['gotpointercapture', true], ['lostpointercapture', true]]);
    console.error('Browser acquired and released pointer capture for ' + clip);
    drag = undefined;
  }
  await until('trial.events.length');
  return page('trial.events.shift()');
}

try {
  const tab = (await send('Target.getTargets')).targetInfos.find(t => t.type === 'page');
  sessionId = (await send('Target.attachToTarget', { targetId: tab.targetId, flatten: true })).sessionId;
  await send('Page.navigate', { url: pathToFileURL(join(dir, 'index.html')).href });
  await until('!!window.trial');
  console.log(JSON.stringify({ ready: true }));
  for await (const line of createInterface({ input: process.stdin })) {
    console.log(JSON.stringify(await perform(JSON.parse(line))));
  }
} finally {
  sessionId = undefined;
  if (browser.exitCode === null && !browser.signalCode) {
    await send('Browser.close').catch(() => browser.kill());
  }
  await exited;
}
