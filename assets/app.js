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
  confirmTwice(stop, { idle: 'running', hover: 'stop', busy: 'stopping…' },
    () => fetch(`/api/stop?${stop.dataset.talk}`, { method: 'POST' }));
}

// 会話はそのままで、裏で実行する。終わると状態が変わり、再読み込みされる
for (const button of bar.querySelectorAll('.run[data-action]')) {
  button.addEventListener('click', async () => {
    button.disabled = true;
    try {
      await fetch(`/api/run?${button.dataset.action}`, { method: 'POST' });
      location.reload();
    } catch (e) {
      gone();
    }
  });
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
    if (!reading || now.split('\n')[0] !== shown.split('\n')[0]) location.reload();
  } catch (e) {
    // 一度つながらないだけでは閉じない。終了を頼んだ後なら、すぐに閉じる
    failures += 1;
    if (exit.disabled || failures >= 2) gone();
  }
}, 2000);
