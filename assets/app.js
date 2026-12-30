// タブと文書は同じ順に並んでいる
const tabs = [...document.querySelectorAll('nav a')];
const docs = [...document.querySelectorAll('main > section')];

function show(index) {
  docs.forEach((d, i) => { d.hidden = i !== index; });
  tabs.forEach((t, i) => {
    if (i === index) t.setAttribute('aria-current', 'page');
    else t.removeAttribute('aria-current');
  });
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

// 文書どうしのリンク([成果物](ARTIFACT.md) など)は、タブの切り替えにする
for (const a of document.querySelectorAll('article a, section a')) {
  const file = (a.getAttribute('href') ?? '').replace(/^\.\//, '');
  const tab = tabs.find((t) => t.hash === `#${file}`);
  if (tab) a.href = tab.hash;
}

const bar = document.querySelector('#status');
const stop = bar.querySelector('.stop');

// memm につながらない間は、進行中と見せない。つながったら、状態が違うので再読み込みされる
function gone() {
  document.body.dataset.state = 'gone';
  bar.className = '';
  bar.textContent = 'memm が終了しています';
}

// 普段は running。カーソルを乗せると、押したらどうなるかを見せる。
// 押し間違いで終了しないよう、2回目で終了する。ほかを押したら元に戻す
let asked = false;
function relabel() {
  if (!stop || stop.disabled) return;
  const aimed = stop.matches(':hover, :focus-visible');
  stop.classList.toggle('asked', asked);
  stop.textContent = asked ? 'sure?' : aimed ? 'stop' : 'running';
}
for (const type of ['mouseenter', 'mouseleave', 'focus', 'blur']) stop?.addEventListener(type, relabel);
document.addEventListener('click', (e) => {
  if (e.target === stop) return;
  asked = false;
  relabel();
});
stop?.addEventListener('click', async () => {
  if (!asked) {
    asked = true;
    relabel();
    return;
  }
  stop.disabled = true;
  stop.classList.remove('asked');
  stop.textContent = 'stopping…';
  try {
    const r = await fetch(`/api/stop?${stop.dataset.talk}`, { method: 'POST' });
    if (!r.ok) location.reload(); // もう別の会話になっている
  } catch (e) {
    gone();
  }
});

setInterval(async () => {
  try {
    const r = await fetch('/api/state', { cache: 'no-store' });
    const [now, shown] = [await r.text(), document.body.dataset.state];
    if (now === shown) return;
    // 一覧を読んでいる間は、会話が変わったときだけ再読み込みする
    const reading = document.querySelector('#actions:popover-open');
    if (!reading || now.split('\n')[0] !== shown.split('\n')[0]) location.reload();
  } catch (e) {
    gone();
  }
}, 2000);
