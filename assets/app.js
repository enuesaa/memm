// タブと文書は同じ順に並んでいる
const tabs = [...document.querySelectorAll('nav a')];
const docs = [...document.querySelectorAll('main > section')];

const titleOf = (head) => {
  const title = head.cloneNode(true);
  for (const mark of title.querySelectorAll('.footnote-reference')) mark.remove();
  return title.textContent.trim();
};

// `## 要点` で始まる文書は、要点だけを見せて、残りの `##` を畳む。開いたものは、再読み込みしても開いておく
docs.forEach((doc, i) => {
  const [first, ...rest] = doc.querySelectorAll(':scope > h2');
  if (!first || titleOf(first) !== '要点') return;
  const fold = (title, before, nodes) => {
    const details = document.createElement('details');
    const summary = document.createElement('summary');
    const key = `open ${tabs[i]?.hash} ${title}`;
    before.before(details);
    summary.append(nodes[0]);
    details.append(summary, ...nodes.slice(1));
    details.open = sessionStorage.getItem(key) !== null;
    details.addEventListener('toggle', () => {
      if (details.open) sessionStorage.setItem(key, '');
      else sessionStorage.removeItem(key);
      follow();
    });
  };
  const notes = [...doc.querySelectorAll(':scope > .footnote-definition')];
  if (notes.length > 0) {
    const head = document.createElement('h2');
    head.textContent = '脚注';
    doc.append(head, ...notes);
    rest.push(head);
  }
  for (const head of rest) {
    const nodes = [head];
    for (let n = head.nextSibling; n && n.localName !== 'h2'; n = n.nextSibling) nodes.push(n);
    fold(titleOf(head), head, nodes);
  }
});

// 見出しへ移る。畳まれていれば開く
function reveal(head) {
  const details = head.closest('details');
  if (details) details.open = true;
  head.scrollIntoView();
}

// 文書の中の見出しへのリンク。空白や記号の書き方の違いは無視する
const plainTitle = (text) => text.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '');
document.addEventListener('click', (e) => {
  const a = e.target.closest('main > section a[href^="#"]');
  if (!a || a.closest('.footnote-reference') || tabs.some((t) => t.hash === a.hash)) return;
  e.preventDefault();
  const wanted = plainTitle(decodeURIComponent(a.getAttribute('href')));
  const heads = [...a.closest('section').querySelectorAll('h2, h3, h4')];
  const head = heads.find((h) => plainTitle(titleOf(h)) === wanted);
  if (head) reveal(head);
});

// 開いている文書の見出しを、本文の左に並べる。URL の # はタブが使うので、リンクにはしない
const toc = document.createElement('ul');
toc.className = 'toc';
document.querySelector('main').prepend(toc);
let marks = [];

function outline(doc) {
  const heads = [...doc.querySelectorAll('h2, h3')];
  marks = heads.length < 2 ? [] : heads.map((head) => {
    const button = document.createElement('button');
    button.textContent = titleOf(head);
    button.addEventListener('click', () => reveal(head));
    const item = document.createElement('li');
    item.className = head.localName;
    item.append(button);
    return { head, button };
  });
  toc.replaceChildren(...marks.map(({ button }) => button.parentElement));
  follow();
}

// 画面の上の方にある見出しを、読んでいる所とみなす
function follow() {
  const now = marks.findLast(({ head }) => head.checkVisibility() && head.getBoundingClientRect().top < 120);
  for (const mark of marks) {
    if (mark === now) mark.button.setAttribute('aria-current', 'true');
    else mark.button.removeAttribute('aria-current');
  }
  // 目次が長いときは、目次の中だけを送る
  const button = now?.button;
  if (!button) return;
  const [box, line] = [toc.getBoundingClientRect(), button.getBoundingClientRect()];
  if (line.top < box.top || line.bottom > box.bottom) toc.scrollTop += line.top - box.top - box.height / 2;
}
addEventListener('scroll', follow, { passive: true });

function show(index) {
  docs.forEach((d, i) => { d.hidden = i !== index; });
  tabs.forEach((t, i) => {
    if (i === index) t.setAttribute('aria-current', 'page');
    else t.removeAttribute('aria-current');
  });
  outline(docs[index]);
}

// 開いているタブは URL の # の後ろに持つ。再読み込みしても、同じタブに戻れる
const indexOfHash = () => tabs.findIndex((t) => t.hash === location.hash);

if (tabs.length > 0) {
  show(Math.max(indexOfHash(), 0));
  addEventListener('hashchange', () => {
    const index = indexOfHash();
    if (index < 0) return;
    show(index);
    // 長い文書の途中で切り替えたら、次の文書は先頭から見せる
    if (tabs[index].parentElement.getBoundingClientRect().top <= bar.offsetHeight) docs[index].scrollIntoView();
  });
}

const timeline = document.querySelector('#timeline');

// 文書どうしのリンク([成果物](ARTIFACT.md) など)は、タブの切り替えにする
for (const a of document.querySelectorAll('article a, section a')) {
  const file = (a.getAttribute('href') ?? '').replace(/^\.\//, '');
  const tab = tabs.find((t) => t.hash === `#${file}`);
  if (tab) a.href = tab.hash;
  // TIMELINE はタブではなく、隅のボタンで開くもの
  else if (timeline && file === 'TIMELINE.md') {
    a.addEventListener('click', (e) => { e.preventDefault(); timeline.showPopover(); });
  }
}

// 脚注は、押した番号のそばに開く。文書の末尾まで移らずに読める
const note = document.createElement('article');
note.className = 'note';
note.popover = 'auto';
document.body.append(note);
document.addEventListener('click', (e) => {
  const a = e.target.closest('.footnote-reference a');
  if (!a) return;
  e.preventDefault();
  const id = decodeURIComponent(a.getAttribute('href').slice(1));
  const found = [...a.closest('article, section').querySelectorAll('.footnote-definition')].find((d) => d.id === id);
  if (!found) return;
  note.replaceChildren(...found.cloneNode(true).childNodes);
  note.querySelector('.footnote-definition-label')?.remove();
  note.showPopover();
  const at = a.getBoundingClientRect();
  const below = at.bottom + 6;
  note.style.left = `${Math.max(12, Math.min(at.left, innerWidth - note.offsetWidth - 12))}px`;
  note.style.top = `${below + note.offsetHeight < innerHeight ? below : at.top - note.offsetHeight - 6}px`;
});
addEventListener('scroll', () => note.hidePopover(), { passive: true });

// 履歴が増えると、終わったときに自分でタブを閉じられない。タブの切り替えは、今の履歴を置き換える
document.addEventListener('click', (e) => {
  const a = e.target.closest('a');
  if (!a || e.metaKey || e.ctrlKey || e.shiftKey || !tabs.some((t) => t.href === a.href)) return;
  e.preventDefault();
  location.replace(a.hash);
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

// 再読み込みの前に開いていたものを、開き直す。返事は、できるまで待つ
const opened = document.getElementById(sessionStorage.getItem('open') ?? '');
if (opened) {
  sessionStorage.removeItem('open');
  opened.showPopover();
}

function reload() {
  const open = document.querySelector(':popover-open');
  if (open?.id) sessionStorage.setItem('open', open.id);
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
