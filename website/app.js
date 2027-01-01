'use strict';

const $ = (selector, scope = document) => scope.querySelector(selector);
const $$ = (selector, scope = document) => [...scope.querySelectorAll(selector)];

const menu = $('.mobile');
function toggleMenu(open) {
  menu.setAttribute('aria-expanded', String(open));
  menu.setAttribute('aria-label', open ? 'Close menu' : 'Open menu');
  $('#navigation').classList.toggle('open', open);
}
menu.addEventListener('click', () => toggleMenu(menu.getAttribute('aria-expanded') !== 'true'));
document.addEventListener('click', event => {
  if (!menu.contains(event.target)) toggleMenu(false);
});
document.addEventListener('keydown', event => {
  if (event.key === 'Escape' && menu.getAttribute('aria-expanded') === 'true') {
    toggleMenu(false);
    menu.focus();
  }
});
$('.nav').addEventListener('focusout', event => {
  if (!event.currentTarget.contains(event.relatedTarget)) toggleMenu(false);
});
function openLinkedSection() {
  if (location.hash === '#source' && $('#source')) $('#source').open = true;
}
window.addEventListener('hashchange', openLinkedSection);
openLinkedSection();
$$('a[href$="#source"]').forEach(a => a.addEventListener('click', () => {
  if ($('#source')) $('#source').open = true;
}));

function choices(attribute, apply) {
  const items = $$('[data-' + attribute + ']');
  items.forEach(button => button.addEventListener('click', () => {
    items.forEach(item => item.setAttribute('aria-pressed', String(item === button)));
    apply(button.dataset[attribute]);
  }));
}
choices('part', name => {
  $$('.part-detail > div').forEach(detail => { detail.hidden = detail.id !== 'part-' + name; });
});
choices('file', name => {
  const example = $('#example');
  example.replaceChildren($('#' + name).content.cloneNode(true));
  example.parentElement.scrollTop = 0;
});
choices('light', mode => {
  const on = mode === 'on';
  $('.agent-visual img').src = on ? 'assets/grade.webp' : 'assets/detail.webp';
  $('#decision').textContent = on ? '+0.8 EV' : 'Original';
});

const tour = {
  live: ['A trim in progress on Black sand while the Codex task above the viewer shows a 6 dB reduction for the surf',
         'Follow the agent’s task above the viewer while you trim the picture below.'],
  edit: ['OVP Studio 0.9.0 on Mac with the North Atlantic project open, three shots on the timeline and the first shot selected in the inspector',
         'Trim a shot, keep linked audio in sync, and move a whole selection in one edit.'],
  color: ['Three color wheels and RGB parade under the close-up in the color workspace',
          'Shape shadows, midtones and highlights with three color wheels. Check the result on live video scopes.'],
  review: ['Agent Review with an eight-frame dissolve waiting for approval',
           'Compare a proposed dissolve with the current cut. Approve it, reject it or request a fresh review.'],
};
choices('mode', name => {
  const [alt, note] = tour[name];
  const img = $('#workspace');
  img.height = name === 'live' ? 1832 : 1840;
  img.src = 'assets/' + name + '.webp';
  img.alt = alt;
  $('#tour-note').textContent = note;
});
$$('[data-expand]').forEach(trigger => trigger.addEventListener('click', () => {
  const dialog = $('#zoom');
  const image = $('img', dialog);
  image.height = $('#workspace').getAttribute('height');
  image.src = $('#workspace').src;
  image.alt = $('#workspace').alt;
  dialog.showModal();
  const viewport = image.parentElement;
  viewport.scrollLeft = (viewport.scrollWidth - viewport.clientWidth) / 2;
}));
$('#zoom')?.addEventListener('click', event => {
  if (event.target === event.currentTarget) event.currentTarget.close();
});

const announcement = document.createElement('span');
announcement.className = 'notice';
announcement.setAttribute('role', 'status');
document.body.append(announcement);
let hideNotice;
function notice(message) {
  announcement.textContent = message;
  clearTimeout(hideNotice);
  hideNotice = setTimeout(() => { announcement.textContent = ''; }, 2300);
}
$$('[data-copy]').forEach(button => button.addEventListener('click', async () => {
  const node = document.getElementById(button.dataset.copy);
  try {
    await navigator.clipboard.writeText(node.textContent);
  } catch {
    const selection = window.getSelection();
    selection.selectAllChildren(node);
    if (!document.execCommand('copy')) {
      notice('Text selected. Use Copy to copy it.');
      return;
    }
    selection.removeAllRanges();
  }
  notice('Copied to clipboard');
  button.classList.add('done');
  $('use', button).setAttribute('href', '#i-check');
  setTimeout(() => {
    button.classList.remove('done');
    $('use', button).setAttribute('href', '#i-copy');
  }, 1700);
}));

// This is a silent preview of two static takes in the downloadable project.
// Each displayed frame uses an integer address and a half-open shot interval.
function setupTimeline() {
  const trim = $('#length');
  const scrub = $('#scrub');
  const track = $('.track');
  const play = $('#play');
  const fps = 24;
  let frame = 0;
  let end = 0;
  let startTime = 0;
  let playing = false;
  let animation;

  function timecode(n) {
    const two = value => String(value).padStart(2, '0');
    return '00:00:' + two(Math.floor(n / fps)) + ':' + two(n % fps);
  }
  function seek(next) {
    frame = Math.min(end - 1, Math.max(0, next));
    $('#closeup').hidden = frame < trim.valueAsNumber;
    $('#tc').value = timecode(frame);
    scrub.value = String(frame);
    scrub.setAttribute('aria-valuetext', timecode(frame));
    track.style.setProperty('--time', frame / end * 100 + '%');
  }
  function pause() {
    playing = false;
    cancelAnimationFrame(animation);
    play.setAttribute('aria-label', 'Play cut');
    play.classList.remove('is-playing');
  }
  function tick(now) {
    const next = Math.floor((now - startTime) * fps / 1000);
    if (next >= end) { seek(end - 1); pause(); return; }
    if (next !== frame) seek(next);
    animation = requestAnimationFrame(tick);
  }
  function togglePlay() {
    if (playing) { pause(); return; }
    if (frame === end - 1) seek(0);
    startTime = performance.now() - 1000 * frame / fps;
    playing = true;
    play.classList.add('is-playing');
    play.setAttribute('aria-label', 'Pause cut');
    animation = requestAnimationFrame(tick);
  }
  function changeCut() {
    const cut = trim.valueAsNumber;
    end = cut + 72;
    scrub.max = end - 1;
    track.style.setProperty('--split', cut / end * 100 + '%');
    $('#seconds').value = (cut / fps).toFixed(2) + ' s';
    trim.setAttribute('aria-valuetext', cut + ' frames at 24 fps');
    $('#duration').textContent = timecode(end);
    const delta = 96 - cut;
    $('#trim-note').textContent = 'A ripple trim moves the next shot ' + delta + (delta === 1 ? ' frame' : ' frames') + ' earlier.';
    seek(frame);
  }
  changeCut();
  trim.addEventListener('input', changeCut);
  play.addEventListener('click', togglePlay);
  $('#restart').addEventListener('click', () => { pause(); seek(0); });
  scrub.addEventListener('input', () => { pause(); seek(scrub.valueAsNumber); });
  scrub.addEventListener('keydown', event => {
    if (event.code === 'Space') { event.preventDefault(); togglePlay(); }
  });
  document.addEventListener('visibilitychange', () => { if (document.hidden) pause(); });
  $('#save-trim').addEventListener('click', () => {
    const tx = JSON.parse($('#trim').content.textContent);
    tx.transactionId = 'trim_' + trim.value;
    tx.operations[0].to = trim.valueAsNumber;
    const blob = new Blob([JSON.stringify(tx, null, 2) + '\n'], {type:'application/json'});
    const anchor = document.createElement('a');
    anchor.href = URL.createObjectURL(blob);
    anchor.download = 'north-atlantic-' + tx.transactionId + '.json';
    anchor.click();
    setTimeout(() => URL.revokeObjectURL(anchor.href), 5000);
  });
}
if ($('#scrub')) setupTimeline();

function updateBoundary() {
  const frame = $('#frame');
  const [n, d] = $('#rate').value.split('/').map(BigInt);
  const out = $('#sample');
  if (!frame.value || !frame.validity.valid) {
    out.value = 'Use a whole frame from 0 to 99,999,999.';
    return;
  }
  const time = BigInt(frame.valueAsNumber) * d;
  const samples = time * 48000n / n;
  out.value = samples.toLocaleString('en-US') + ' samples · ' +
    (Number(time) / Number(n)).toFixed(6) + ' s';
}
if ($('#sample')) {
  $('#frame').addEventListener('input', updateBoundary);
  $('#rate').addEventListener('change', updateBoundary);
  updateBoundary();
}

// The tall view and its guide share the same position within the available travel.
const crop = $('input#crop[type="range"]');
if (crop) {
  function reframe() {
    $('.crop-pair').style.setProperty('--framing', crop.value + '%');
  }
  crop.addEventListener('input', reframe);
  $('#center-crop').addEventListener('click', () => {
    crop.value = 50;
    reframe();
    crop.focus();
  });
  reframe();
}

const toc = $$('.contents a[href^="#"]');
if (toc.length) {
  const sections = toc.map(link => $(link.hash));
  const sidebar = $('.contents');
  let current;
  let scheduled = false;
  function indicateChapter() {
    const index = sections.findLastIndex(section => section.getBoundingClientRect().top < 170);
    scheduled = false;
    const active = toc[Math.max(0, index)];
    if (current === active) return;
    current?.removeAttribute('aria-current');
    current = active;
    active.setAttribute('aria-current', 'true');
    // Scroll only the chapter list. Leave mobile layouts and search results alone.
    if (active.offsetParent === sidebar && sidebar.scrollHeight > sidebar.clientHeight) {
      const header = $('#manual-search', sidebar)?.offsetHeight || 0;
      const bottom = active.offsetTop + active.offsetHeight;
      if (bottom > sidebar.scrollTop + sidebar.clientHeight) sidebar.scrollTop = bottom - sidebar.clientHeight;
      else if (active.offsetTop < sidebar.scrollTop + header) sidebar.scrollTop = active.offsetTop - header;
    }
  }
  document.addEventListener('scroll', () => {
    if (!scheduled) { scheduled = true; requestAnimationFrame(indicateChapter); }
  }, {passive:true});
  indicateChapter();
}
