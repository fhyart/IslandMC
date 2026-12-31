// Плашка с «жидким» пузырьком: у левого и правого края свои пружины, поэтому в движении он вытягивается.
export function dock(el, onPick) {
  const items = [...el.querySelectorAll('.set:not(.over) .it')], over = el.querySelector('.over'), bub = el.querySelector('.bubble'), calm = matchMedia('(prefers-reduced-motion: reduce)');
  let cur = 0, L = 0, R = 0, vl = 0, vr = 0, tl = 0, tr = 0, run = false, last = 0, drag = null, grow = 0, H = 72;
  const box = i => { const a = items[i], x = a.offsetLeft - items[0].offsetLeft; return [x, x + a.offsetWidth]; };
  const paint = () => {
    const w = R - L, w0 = items[0].offsetWidth, st = Math.max(0, w / w0 - 1), sq = Math.min(9, st * 9) - grow * 3, W = over.offsetWidth, r = Math.min(H / 2, w / 2);
    // только обрезка: раскладка страницы не пересчитывается
    bub.style.clipPath = over.style.clipPath = `inset(${sq}px ${W - R}px ${sq}px ${L}px round ${r}px)`;
  };
  const step = now => {
    let dt = Math.min(.032, (now - last) / 1000 || .016); last = now; const right = (tl + tr) / 2 > (L + R) / 2;
    for (let i = 0; i < 4; i++) { // передний край быстрее, задний догоняет
      const h = dt / 4, f = [430, 34], s = [210, 25], a = right ? s : f, b = right ? f : s;
      vl += ((tl - L) * a[0] - vl * a[1]) * h; L += vl * h; vr += ((tr - R) * b[0] - vr * b[1]) * h; R += vr * h; if (R - L < 40) R = L + 40;
    }
    grow += ((drag && drag.on ? 1 : 0) - grow) * Math.min(1, dt * 14);
    run = !!drag || Math.abs(tl - L) + Math.abs(tr - R) + Math.abs(vl) * .05 + Math.abs(vr) * .05 + grow > .15; if (!run) { L = tl; R = tr; vl = vr = grow = 0; } paint(); if (run) requestAnimationFrame(step);
  };
  const wake = () => { if (calm.matches) { L = tl; R = tr; grow = 0; paint(); return; } if (!run) { run = true; last = performance.now(); requestAnimationFrame(step); } };
  const go = (i, say = true) => { const was = cur; cur = i; [tl, tr] = box(i); items.forEach((a, k) => { a.setAttribute('aria-selected', k === i); a.tabIndex = k === i ? 0 : -1; }); wake(); if (say && was !== i) onPick(i, was); };
  const near = x => { const q = x - over.getBoundingClientRect().left; let b = 0, d = 1e9; items.forEach((a, i) => { const m = Math.abs(box(i)[0] + a.offsetWidth / 2 - q); if (m < d) { d = m; b = i; } }); return b; };
  el.addEventListener('pointerdown', e => { if (e.button) return; drag = { x: e.clientX, on: false }; el.setPointerCapture(e.pointerId); });
  el.addEventListener('pointermove', e => { if (!drag) return; if (!drag.on && Math.abs(e.clientX - drag.x) > 6) drag.on = true; if (!drag.on) return; const w = items[0].offsetWidth, W = over.offsetWidth, c = Math.max(w / 2, Math.min(W - w / 2, e.clientX - over.getBoundingClientRect().left)); tl = c - w / 2; tr = c + w / 2; wake(); });
  const up = e => { if (!drag) return; drag = null; const i = near(e.clientX); go(i); items[i].focus({ preventScroll: true }); };
  el.addEventListener('pointerup', up); el.addEventListener('pointercancel', () => { drag = null; go(cur, false); });
  el.addEventListener('click', e => { const i = items.indexOf(e.target.closest('.it')); if (i >= 0 && !e.detail) go(i); }); // Enter и пробел
  el.addEventListener('keydown', e => { const k = { ArrowRight: 1, ArrowLeft: -1 }[e.key]; if (k) { const i = (cur + k + items.length) % items.length; go(i); items[i].focus(); e.preventDefault(); } });
  const fit = () => { H = items[0].offsetHeight; [tl, tr] = box(cur); L = tl; R = tr; vl = vr = 0; paint(); }; addEventListener('resize', fit); fit(); document.fonts?.ready.then(fit);
  return { go, state: () => ({ cur, L, R, tl, tr }) };
}
