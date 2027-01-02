const artifact = document.querySelector('[data-file="ARTIFACT.md"]');

// 一番上の `## 要点` は、README の下に移し、見出しの代わりに印を付ける。続きがなければ移さない
const first = artifact?.firstElementChild;
const readme = document.querySelector('header article');
if (readme && first?.localName === 'h2' && first.textContent.trim() === '要点' && artifact.querySelector('h2 ~ h2')) {
  const summary = document.createElement('div');
  summary.dataset.file = 'ARTIFACT.md';
  first.remove();
  summary.innerHTML = '<svg class="mark" viewBox="0 0 24 24" role="img" aria-label="要点"><circle cx="12" cy="12" r="9"/><path d="M8 12.5l2.8 2.8L16 9.5"/></svg>';
  while (artifact.firstElementChild.localName !== 'h2') summary.append(artifact.firstChild);
  readme.append(summary);
}

// 一気に全部を見せないように、ARTIFACT と NOTE は `##` ごとに畳む
for (const head of document.querySelectorAll('main :is([data-file="ARTIFACT.md"], [data-file="NOTE.md"]) > h2')) {
  const details = document.createElement('details');
  const summary = document.createElement('summary');
  head.before(details);
  while (details.nextSibling && (details.nextSibling === head || details.nextSibling.localName !== 'h2')) details.append(details.nextSibling);
  summary.append(head);
  details.prepend(summary);
}

// 開け閉めしたものは、再読み込みしてもそのままにする
for (const details of document.querySelectorAll('main details')) {
  const key = `open ${details.dataset.file ?? ''} ${details.querySelector('h2').textContent}`;
  const saved = sessionStorage.getItem(key);
  if (saved !== null) details.open = saved === 'true';
  details.addEventListener('toggle', () => sessionStorage.setItem(key, details.open));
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
  const from = file || a.closest('[data-file]')?.dataset.file;
  const doc = from ? files.find((f) => f.dataset.file === from) : files[0];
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


// memm が終わったら、タブを閉じる。ブラウザが閉じさせなければ、操作の帯を消して文書だけを残す(CSS)。
// 同じポートで memm がまた動いたら、状態が違うので再読み込みされる
function gone() {
  if (document.body.dataset.state === 'gone') return;
  document.body.dataset.state = 'gone';
  window.close();
}

// 再読み込みの前に履歴を開いていたら、開き直す
if (sessionStorage.getItem('open') !== null) {
  sessionStorage.removeItem('open');
  timeline?.showPopover();
}

function reload() {
  if (timeline?.matches(':popover-open')) sessionStorage.setItem('open', '');
  location.reload();
}

// memm を終わらせる
const exit = document.querySelector('.exit');
exit.addEventListener('click', async () => {
  exit.disabled = true;
  exit.textContent = 'exiting…';
  try {
    const r = await fetch(`/api/exit?${exit.dataset.pid}`, { method: 'POST' });
    if (!r.ok) location.reload(); // もう別の memm になっている
  } catch (e) {
    gone();
  }
});

let failures = 0;
setInterval(async () => {
  try {
    const r = await fetch('/api/state', { cache: 'no-store' });
    const [now, shown] = [await r.text(), document.body.dataset.state];
    failures = 0;
    // 終了を待つ間に再読み込みすると、つながらない画面になる
    if (now === shown || exit.disabled) return;
    reload();
  } catch (e) {
    // 一度つながらないだけでは閉じない。終了を頼んだ後なら、すぐに閉じる
    failures += 1;
    if (exit.disabled || failures >= 2) gone();
  }
}, 2000);
