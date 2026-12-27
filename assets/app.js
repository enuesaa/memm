let last = null;
async function tick() {
  try {
    const r = await fetch('/api/state', { cache: 'no-store' });
    const t = await r.text();
    if (last !== null && t !== last) location.reload();
    last = t;
  } catch (e) {}
}
tick();
setInterval(tick, 2000);
