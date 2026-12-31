import { $, $$, S, on, closeMenu, toast, boot, inst, T } from './core.js';
import { scene } from './scene.js';
import { dock } from './dock.js';
import { home, builds, launch, revive } from './builds.js';
import { modrinth } from './modrinth.js';
import { account, wakeSkin } from './account.js';
import { settings } from './settings.js';
import { server, update } from './extra.js';

const NV = ['play', 'builds', 'mods', 'skin', 'set'], V = NV.map(n => $('#v-' + n)); let seen = false;
const D = dock($('.dock'), (i, was) => { closeMenu(); const dir = i > was ? 1 : -1; V[i].style.transition = 'none'; V[i].style.setProperty('--from', dir); V[i].offsetWidth; V[i].style.transition = ''; V[was].style.setProperty('--from', -dir); V.forEach((v, k) => { v.classList.toggle('on', k === i); v.inert = k !== i; }); if (i === 2 && !seen) { seen = true; modrinth(); } if (i === 3) wakeSkin(); });
V.forEach((v, k) => v.inert = k !== 0); on('go', n => { if (n === 'mods') seen = true; D.go(NV.indexOf(n)); }); $('.me').onclick = () => D.go(3);
addEventListener('pointerdown', e => { if (!e.target.closest('.menu')) closeMenu(); }, true); addEventListener('keydown', e => { if (e.key === 'Escape') closeMenu(); const m = $('.menu'); if (m && /Arrow(Up|Down)/.test(e.key)) { const b = $$('button', m), k = b.indexOf(document.activeElement); b[(k + (e.key === 'ArrowDown' ? 1 : -1) + b.length) % b.length].focus(); e.preventDefault(); } }); addEventListener('blur', closeMenu);
const look = () => document.documentElement.style.setProperty('--glass', `rgba(16,16,18,${S.set.glass / 100})`); look(); let bg = null; on('set', () => { look(); bg?.redraw(); home(); builds(); });
const B = await boot().catch(e => { toast(e.message); return {}; }); revive(B.run || []); $$('.dock span').forEach(e => e.textContent = T(e.textContent)); $$('[aria-label]').forEach(e => e.setAttribute('aria-label', T(e.getAttribute('aria-label')))); look(); home(); builds(); account(); settings(); server(); if (S.set.UpdateCheck) update(); const byLink = a => { const i = a && inst(a.id); if (i) launch(i, { server: a.server, world: a.world }); else if (a) toast('Сборка из ярлыка не нашлась'); }; byLink(B.args); on('@args', d => byLink(d.a));
const G = $$('.dock,.me,.panel'); const opt = { get dim() { return !V[0].classList.contains('on'); }, get snow() { return S.set.bgSnow; }, get motion() { return S.set.bgMotion; }, get mono() { return S.set.bgMono; }, get pic() { return S.set.bgKind === 'own' ? S.set.bgPic : ''; }, get lights() { const m = new Date().getMonth(); return S.set.bgLights === 'on' || S.set.bgLights === 'auto' && (m === 11 || m === 0); }, get north() { return S.set.bgAurora; }, get fps() { return S.set.bgEco ? 30 : 60; }, glass: () => V[0].classList.contains('on') ? [...G, ...$$('#v-play .glass')] : G };
bg = await scene($('#scene'), window.IMG, window.CHIM, opt); if (!bg) document.body.classList.add('flat'); window.UI = { D, S, bg };
