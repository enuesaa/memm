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
    if (tabs[index].parentElement.getBoundingClientRect().top <= 0) docs[index].scrollIntoView();
  });
}

// 文書どうしのリンク([計画](PLAN.md) など)は、タブの切り替えにする
for (const a of document.querySelectorAll('article a, section a')) {
  const file = (a.getAttribute('href') ?? '').replace(/^\.\//, '');
  const tab = tabs.find((t) => t.hash === `#${file}`);
  if (tab) a.href = tab.hash;
}

// 終了を頼んだら、次の会話が始まるまで、再読み込みしても一覧を開いたままにする
const stop = document.querySelector('#actions .stop');
if (sessionStorage.following) {
  if (stop && !stop.disabled) sessionStorage.removeItem('following');
  else document.querySelector('#actions').showPopover();
}
// 押し間違いで終了しないよう、2回目で終了する。ほかを押したら元に戻す
document.addEventListener('click', (e) => {
  if (stop && e.target !== stop && !stop.disabled) stop.textContent = '進行中';
});
stop?.addEventListener('click', async () => {
  if (stop.textContent === '進行中') {
    stop.textContent = '終了します？';
    return;
  }
  stop.disabled = true;
  stop.textContent = '終了中…';
  try {
    const r = await fetch(`/api/stop?${stop.dataset.talk}`, { method: 'POST' });
    if (r.ok) sessionStorage.following = '1';
    else location.reload(); // もう別の会話になっている
  } catch (e) {
    stop.textContent = 'memm が終了しています';
  }
});

setInterval(async () => {
  try {
    const r = await fetch('/api/state', { cache: 'no-store' });
    const [now, shown] = [await r.text(), document.body.dataset.state];
    if (now === shown) return;
    // 一覧を読んでいる間は、会話が変わったときだけ再読み込みする
    const reading = document.querySelector('#actions:popover-open') && !sessionStorage.following;
    if (!reading || now.split('\n')[0] !== shown.split('\n')[0]) location.reload();
  } catch (e) {}
}, 2000);
