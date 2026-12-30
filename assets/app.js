// 一気に全部を見せないように、ARTIFACT は `##` ごとに畳む。`## 要点` だけは開いておく
for (const head of document.querySelectorAll('[data-file="ARTIFACT.md"] > h2')) {
  if (head.textContent.trim() === '要点') continue;
  const details = document.createElement('details');
  const summary = document.createElement('summary');
  head.before(details);
  while (details.nextSibling && (details.nextSibling === head || details.nextSibling.localName !== 'h2')) details.append(details.nextSibling);
  summary.append(head);
  details.prepend(summary);
}

// 開いたものは、再読み込みしても開いておく
for (const details of document.querySelectorAll('main details')) {
  const key = `open ${details.dataset.file ?? ''} ${details.querySelector('h2').textContent}`;
  details.open = sessionStorage.getItem(key) !== null;
  details.addEventListener('toggle', () => {
    if (details.open) sessionStorage.setItem(key, '');
    else sessionStorage.removeItem(key);
  });
}

// 見出しへ移る。畳まれていれば開く
function reveal(target) {
  const details = target.closest('details');
  if (details) details.open = true;
  target.scrollIntoView();
}

const timeline = document.querySelector('#timeline');

// 文書の中の見出しや、ほかの文書([メモ](NOTE.md) など)へのリンク。見出しの空白や記号の違いは無視する
const plainTitle = (text) => text.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '');
document.addEventListener('click', (e) => {
  const a = e.target.closest('header article a, main a');
  if (!a) return;
  const href = decodeURIComponent(a.getAttribute('href') ?? '').replace(/^\.\//, '');
  const [file, title] = href.split('#');
  const files = [...document.querySelectorAll('main [data-file]')];
  const doc = file ? files.find((f) => f.dataset.file === file) : a.closest('[data-file]') ?? files[0];
  if (timeline && file === 'TIMELINE.md') timeline.showPopover();
  else if (title) {
    const heads = [...(doc?.querySelectorAll('h2, h3, h4') ?? [])];
    const head = heads.find((h) => plainTitle(h.textContent) === plainTitle(title));
    if (head) reveal(head);
    else if (file && !doc) return;
  } else if (doc) reveal(doc);
  else return;
  e.preventDefault();
});

const bar = document.querySelector('#status');
const stop = bar.querySelector('.stop');

// memm が終わったら、タブを閉じる。ブラウザが閉じさせなければ、操作の帯を消して文書だけを残す(CSS)。
// 同じポートで memm がまた動いたら、状態が違うので再読み込みされる
function gone() {
  if (document.body.dataset.state === 'gone') return;
  document.body.dataset.state = 'gone';
  window.close();
}

// 終了のボタン。普段は idle、カーソルを乗せると hover の文字で、押したらどうなるかを見せる。
// 押し間違いで終了しないよう、2回目で終了する。ほかを押したら元に戻す
function confirmTwice(button, { idle, hover, busy }, send) {
  let asked = false;
  button.style.width = `${button.offsetWidth}px`; // 文字が変わっても、並びを動かさない
  const relabel = () => {
    if (button.disabled) return;
    const aimed = button.matches(':hover, :focus-visible');
    button.classList.toggle('asked', asked);
    button.textContent = asked ? 'really?' : aimed ? hover : idle;
  };
  for (const type of ['mouseenter', 'mouseleave', 'focus', 'blur']) button.addEventListener(type, relabel);
  document.addEventListener('click', (e) => {
    if (e.target === button) return;
    asked = false;
    relabel();
  });
  button.addEventListener('click', async () => {
    if (!asked) {
      asked = true;
      relabel();
      return;
    }
    button.disabled = true;
    button.classList.remove('asked');
    button.textContent = busy;
    try {
      const r = await send();
      if (!r.ok) location.reload(); // もう別の会話か、別の memm になっている
    } catch (e) {
      gone();
    }
  });
}

if (stop) {
  confirmTwice(stop, { idle: stop.textContent, hover: 'stop', busy: stop.textContent },
    () => fetch(`/api/stop?${stop.dataset.talk}`, { method: 'POST' }));
}

// 会話を終わらせて実行し、終わったら戻る。戻ったときに、返事を開いて見せる
for (const button of bar.querySelectorAll('.run')) {
  button.addEventListener('click', async () => {
    button.disabled = true;
    const { talk, action } = button.dataset;
    try {
      const r = await fetch(`/api/run?${talk}&${action}`, { method: 'POST' });
      if (r.ok) sessionStorage.setItem('open', `result-${action}`);
      location.reload();
    } catch (e) {
      gone();
    }
  });
}

// スライド。`##` ごとに1枚にして、画面いっぱいに1枚ずつ見せる
const deck = document.querySelector('.slides');
let slideAt = Number(sessionStorage.getItem('slide') ?? 0);
sessionStorage.removeItem('slide');
if (deck) {
  const slides = [...deck.querySelectorAll(':scope > h2')].map((head) => {
    const slide = document.createElement('div');
    for (let n = head.nextSibling; n && n.localName !== 'h2'; n = head.nextSibling) slide.append(n);
    slide.prepend(head);
    return slide;
  });
  const count = document.createElement('span');
  const close = document.createElement('button');
  close.textContent = '×';
  close.ariaLabel = 'close';
  close.addEventListener('click', () => deck.hidePopover());
  if (slides.length > 0) deck.replaceChildren(...slides, count, close);
  const turn = (to) => {
    slideAt = Math.max(0, Math.min(to, slides.length - 1));
    slides.forEach((s, i) => { s.hidden = i !== slideAt; });
    count.textContent = `${slideAt + 1} / ${slides.length}`;
  };
  turn(slideAt);
  deck.addEventListener('toggle', (e) => { if (e.newState === 'closed') turn(0); });
  // 左の3分の1で戻り、ほかで進む
  deck.addEventListener('click', (e) => {
    if (e.target === close || !getSelection().isCollapsed) return;
    turn(slideAt + (e.clientX < innerWidth / 3 ? -1 : 1));
  });
  addEventListener('keydown', (e) => {
    if (!deck.matches(':popover-open') || e.metaKey || e.ctrlKey || e.altKey) return;
    const step = { ArrowRight: 1, ArrowDown: 1, ' ': 1, Enter: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
    if (!step || (e.target === close && !e.key.startsWith('Arrow'))) return;
    e.preventDefault();
    turn(slideAt + step);
  });
}

// 再読み込みの前に開いていたものを、開き直す。返事は、できるまで待つ
const opened = document.getElementById(sessionStorage.getItem('open') ?? '');
// 実行が終わるまでは、前のものを開かない
if (opened && !document.querySelector(`[popovertarget="${opened.id}"]`)?.disabled) {
  sessionStorage.removeItem('open');
  opened.showPopover();
}

function reload() {
  const open = document.querySelector(':popover-open');
  if (open?.id) sessionStorage.setItem('open', open.id);
  if (open && open === deck) sessionStorage.setItem('slide', slideAt);
  location.reload();
}

for (const button of bar.querySelectorAll('.copy')) {
  button.addEventListener('click', async () => {
    await navigator.clipboard.writeText(button.dataset.text);
    button.textContent = '✓';
    setTimeout(() => { button.textContent = 'copy'; }, 1500);
  });
}

const exit = document.querySelector('.exit');
confirmTwice(exit, { idle: 'exit', hover: 'exit', busy: 'exiting…' },
  () => fetch(`/api/exit?${exit.dataset.pid}`, { method: 'POST' }));

let failures = 0;
setInterval(async () => {
  try {
    const r = await fetch('/api/state', { cache: 'no-store' });
    const [now, shown] = [await r.text(), document.body.dataset.state];
    failures = 0;
    // 終了を待つ間に再読み込みすると、つながらない画面になる
    if (now === shown || exit.disabled) return;
    // 履歴や返事を読んでいる間は、会話が変わったときだけ再読み込みする
    const reading = document.querySelector(':popover-open');
    if (!reading || now.split('\n')[0] !== shown.split('\n')[0]) reload();
  } catch (e) {
    // 一度つながらないだけでは閉じない。終了を頼んだ後なら、すぐに閉じる
    failures += 1;
    if (exit.disabled || failures >= 2) gone();
  }
}, 2000);
