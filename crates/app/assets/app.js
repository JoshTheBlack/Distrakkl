// Only what a server can't do: dragging, copying, passkeys, and opening a panel over the page.
(() => {
  const $ = (s, el = document) => el.querySelector(s);
  const all = (s, el = document) => [...el.querySelectorAll(s)];
  const here = document.currentScript.src;
  const csrf = () => $('meta[name=csrf]')?.content ?? '';

  const say = (text, bad) => {
    const box = $('#notices');
    if (!box) return;
    const p = document.createElement('p');
    p.className = bad ? 'notice bad' : 'notice';
    p.textContent = text;
    box.append(p);
    setTimeout(() => p.remove(), bad ? 8000 : 4000);
  };

  // --- parts of pages ---
  // A page that is changed in place carries its version once, and every form in it sends the same.
  const version = () => $('[data-version]')?.dataset.version;
  document.addEventListener('htmx:configRequest', e => {
    e.detail.headers['X-CSRF'] = csrf();
    // Parts that stay while the board around them is drawn again carry an older version.
    if (version() && e.detail.verb === 'post' && e.detail.parameters.version !== undefined) e.detail.parameters.version = version();
  });
  document.addEventListener('version', e => {
    $('[data-version]').dataset.version = e.detail.value;
    all('[name=version]').forEach(i => { i.value = e.detail.value; });
  });
  document.addEventListener('htmx:afterSwap', e => {
    const d = e.target.closest?.('dialog');
    if (d && !d.open) d.showModal();
  });
  document.addEventListener('htmx:load', e => ready(e.target));
  // What can be done with something small opens beside it, wherever there's room.
  document.addEventListener('htmx:afterSwap', e => {
    const offer = $('#offer');
    if (e.target !== offer) { if (offer?.matches(':popover-open')) offer.hidePopover(); return; }
    const by = e.detail.requestConfig.elt.getBoundingClientRect();
    offer.showPopover();
    const { offsetWidth: w, offsetHeight: h } = offer;
    const below = by.bottom + 6 + h < innerHeight;
    offer.style.setProperty('left', `${Math.max(8, Math.min(by.left, innerWidth - w - 8))}px`);
    offer.style.setProperty('top', `${Math.max(8, below ? by.bottom + 6 : by.top - h - 6)}px`);
  });
  addEventListener('scroll', () => { const o = $('#offer'); if (o?.matches(':popover-open')) o.hidePopover(); }, { passive: true });
  // Lists that scroll by themselves stay where they were when what they are in is swapped.
  let scrolled = new Map();
  const lists = () => all('.pool, .keep').map((p, i) => [p.id || i, p]);
  document.addEventListener('htmx:beforeSwap', () => { scrolled = new Map(lists().map(([k, p]) => [k, p.scrollTop])); });
  document.addEventListener('htmx:afterSwap', () => lists().forEach(([k, p]) => { p.scrollTop = scrolled.get(k) ?? 0; }));
  // Something hidden leaves the calendar, and the last of a day takes the day along.
  document.addEventListener('gone', e => {
    all(`.hiding .card:has([data-marks^="${e.detail.value}-"])`).forEach(card => {
      const day = card.closest('.day');
      card.remove();
      if (day && !$('.card', day)) day.remove();
    });
  });
  // The card of a title in a list stands level with its line, as far as it fits on the screen.
  document.addEventListener('pointerover', e => {
    const line = e.target.closest('#news li'), card = line && $('.glance', line);
    if (card && !line.contains(e.relatedTarget)) card.style.setProperty('top', `${Math.max($('.top').offsetHeight + 12, Math.min(line.getBoundingClientRect().top - 20, innerHeight - card.offsetHeight - 12))}px`);
  });

  // A calendar that is filtered from one of its cards stays at the day it was showing.
  let day;
  document.addEventListener('htmx:beforeSwap', e => {
    const d = e.detail.target.matches('main') && all('.day').find(d => d.getBoundingClientRect().bottom > 120);
    day = d && [d.id, d.getBoundingClientRect().top];
  });
  document.addEventListener('htmx:afterSettle', () => {
    const d = day && document.getElementById(day[0]);
    if (d) scrollBy(0, d.getBoundingClientRect().top - day[1]);
    day = null;
  });

  // --- filters ---
  // A list that was open is still open after the panel is drawn again.
  let open = [];
  document.addEventListener('htmx:beforeSwap', () => { open = all('#side details[open]').map(d => $('[id]', d)?.id); });
  document.addEventListener('htmx:afterSettle', () => { open.forEach(i => { const d = i && document.getElementById(i)?.closest('details'); if (d && !d.open) d.open = true; }); open = []; });
  // Something is either let in or kept out, and typing in a list isn't a change to the filter yet.
  document.addEventListener('change', e => {
    if (e.target.matches('[data-narrow]')) return e.stopPropagation();
    const row = e.target.checked && e.target.closest('.values li');
    if (row) all(':checked', row).forEach(i => { if (i !== e.target) i.checked = false; });
  }, true);
  document.addEventListener('input', e => {
    if (!e.target.matches('[data-narrow]')) return;
    const said = e.target.value.trim(), list = e.target.closest('.values'), add = $('.new', list);
    let same = false;
    all('li:not(.batch)', list).forEach(li => {
      const name = $('.grow', li).textContent.toLowerCase();
      same ||= name === said.toLowerCase();
      li.hidden = !name.includes(said.toLowerCase());
    });
    // What went together stands under one line, which opens when something in it was meant.
    all('.batch', list).forEach(b => { const any = $('details li:not([hidden])', b); b.hidden = !any; $('details', b).open = !!said && !!any; });
    if (add) { add.hidden = !said || same; $('[data-said]', add).textContent = `“${said}”`; }
  });
  document.addEventListener('keydown', e => { if (e.key === 'Enter' && e.target.matches?.('[data-narrow]')) e.preventDefault(); });

  // --- the frame ---
  const root = document.documentElement;
  const measure = new ResizeObserver(([m]) => root.style.setProperty('--top', `${m.target.offsetHeight}px`));
  const watch = () => { const top = $('.top'); if (top) { measure.disconnect(); measure.observe(top); } };
  watch();
  document.addEventListener('htmx:afterSettle', watch);
  const tuck = () => document.body.classList.toggle('tucked', scrollY > 40);
  addEventListener('scroll', tuck, { passive: true });
  tuck();
  // What slides out beside a poster goes to the side that has room.
  document.addEventListener('pointerover', e => {
    const card = e.target.closest('.posters .card');
    if (card && !card.contains(e.relatedTarget)) card.classList.toggle('flip', card.getBoundingClientRect().right + 310 > $('main').getBoundingClientRect().right);
  });
  document.addEventListener('keydown', e => {
    if (e.target.closest('input, select, textarea, dialog') || $('dialog[open]') || e.ctrlKey || e.metaKey || e.altKey) return;
    const b = $(`[data-key="${CSS.escape(e.key)}"]`);
    if (b) { e.preventDefault(); b.click(); }
  });
  // An old code from the games. Once it's clearly being entered, its keys do nothing else here, so
  // that the arrows don't answer questions on the way.
  const code = ['arrowup', 'arrowup', 'arrowdown', 'arrowdown', 'arrowleft', 'arrowright', 'arrowleft', 'arrowright', 'b', 'a'];
  let entered = 0;
  addEventListener('keydown', async e => {
    const key = e.key?.toLowerCase();
    if (key !== code[entered]) { entered = key !== code[0] ? 0 : entered === 2 ? 2 : 1; return; }
    entered += 1;
    if (entered > 2) e.stopPropagation();
    if (entered < code.length) return;
    entered = 0;
    const out = new AudioContext();
    try {
      const file = await fetch(new URL('distrakt.mp3', here));
      const tune = out.createBufferSource();
      tune.buffer = await out.decodeAudioData(await file.arrayBuffer());
      tune.connect(out.destination);
      tune.onended = () => out.close();
      tune.start();
    } catch { out.close(); }
  }, true);
  let undo;
  document.addEventListener('htmx:responseError', e => {
    undo?.();
    const page = new DOMParser().parseFromString(e.detail.xhr.responseText, 'text/html');
    say($('[data-message]', page)?.textContent || 'That didn’t work. Please try again.', true);
  });
  document.addEventListener('htmx:sendError', () => { undo?.(); say('The server can’t be reached.', true); });
  document.addEventListener('say', e => say(e.detail.value ?? e.detail));

  document.addEventListener('click', async e => {
    // Menus close when something else is pressed, and a card opens wherever it has nothing of its own.
    all('details.menu[open]').forEach(m => { if (!m.contains(e.target)) m.open = false; });
    const card = e.target.closest('.card');
    if (card && !e.target.closest('a, button, details, form') && !String(getSelection())) $('.name', card)?.click();
    const d = e.target.closest('dialog');
    if (d && (e.target === d || e.target.closest('[data-close]'))) { e.preventDefault(); d.close(); d.replaceChildren(); return; }
    const copy = e.target.closest('[data-copy]');
    if (copy) {
      // Either what to copy, or where it is.
      const what = copy.dataset.copy, from = what.startsWith('#') ? $(what) : { value: what };
      try {
        await navigator.clipboard.writeText(from.value ?? from.textContent);
        copy.classList.add('done');
        copy.textContent = 'Copied';
      } catch { from.select?.(); say('Copying isn’t allowed here. Select the text and copy it yourself.', true); }
    }
    // Only the browser knows which time zone this device keeps.
    const here = e.target.closest('[data-here]');
    if (here) here.closest('form').elements[here.dataset.here].value = Intl.DateTimeFormat().resolvedOptions().timeZone;
    const key = e.target.closest('[data-passkey]');
    if (key) { e.preventDefault(); passkey(key); }
  });

  // --- passkeys ---
  const bytes = s => Uint8Array.from(atob(s.replace(/-/g, '+').replace(/_/g, '/')), c => c.charCodeAt(0));
  const text = b => btoa(String.fromCharCode(...new Uint8Array(b))).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  const post = async (url, body) => {
    const r = await fetch(url, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
    const answer = await r.json().catch(() => ({}));
    if (!r.ok) throw new Error(answer.error || 'That didn’t work. Please try again.');
    return answer;
  };
  const passkey = async button => {
    const what = button.dataset.passkey;
    const field = n => $(`[name=${n}]`)?.value ?? '';
    if (!window.PublicKeyCredential) return say('This browser can’t use passkeys here. The address must start with https://.', true);
    button.disabled = true;
    try {
      const ticket = button.dataset.ticket ?? '';
      const o = await post('/auth/passkey/options', { what, ticket, name: field('name') });
      o.challenge = bytes(o.challenge);
      let next;
      if (what === 'create') {
        o.user.id = bytes(o.user.id);
        o.excludeCredentials = o.excludeCredentials.map(c => ({ ...c, id: bytes(c.id) }));
        const { id, response: r } = await navigator.credentials.create({ publicKey: o });
        const reply = { id, client: text(r.clientDataJSON), auth: text(r.getAuthenticatorData()), key: text(r.getPublicKey()), alg: r.getPublicKeyAlgorithm() };
        const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
        ({ next } = await post('/auth/passkey/add', { ticket, name: field('name'), label: field('label'), zone, csrf: csrf(), reply }));
      } else {
        const { id, response: r } = await navigator.credentials.get({ publicKey: o });
        ({ next } = await post('/auth/passkey/login', { id, client: text(r.clientDataJSON), auth: text(r.authenticatorData), signature: text(r.signature) }));
      }
      location.assign(button.dataset.next || next);
    } catch (e) {
      // Closing the browser's own window isn't a problem worth reporting.
      if (e.name === 'InvalidStateError') say('This device already has a passkey for you.', true);
      else if (e.name === 'NotAllowedError' || e.name === 'AbortError') { /* closed by the person */ }
      // The browser's own words for this don't help anyone.
      else if (e instanceof DOMException) say(`Your browser or device couldn’t use a passkey (${e.name}). Try another browser, or keep the passkey in a password manager or on your phone.`, true);
      else say(e.message, true);
    }
    button.disabled = false;
  };

  // --- picking titles on a board ---
  const picks = () => all('.tile :checked');
  const tally = () => {
    const board = $('#board');
    if (!board) return;
    const n = picks().length;
    board.classList.toggle('many', n > 1);
    all('[data-picked]').forEach(p => { p.textContent = n > 1 ? `${n} picked.` : ''; });
  };
  const drop = () => { picks().forEach(i => { i.checked = false; }); tally(); };
  // As in a list of files: a click picks one, Ctrl adds or takes away, Shift takes all in between.
  // On a touch screen every tap adds. Browsers don't agree on what such clicks do to a label, so
  // it's all decided here. The space bar still works as on any checkbox.
  let before = null;
  document.addEventListener('click', e => {
    const tile = e.target.closest('.tile');
    if (!tile || e.target.closest('.part')) return;
    const box = $('input', tile);
    if (e.target === box) { before = box; tally(); return; }
    e.preventDefault();
    const row = all('.tile input');
    const touch = e.pointerType === 'touch' || matchMedia('(hover: none)').matches;
    if (e.shiftKey && row.includes(before)) {
      const [a, b] = [row.indexOf(before), row.indexOf(box)].sort((x, y) => x - y);
      row.slice(a, b + 1).forEach(i => { i.checked = true; });
      tally();
      return;
    }
    const on = e.ctrlKey || e.metaKey || touch ? !box.checked : !(box.checked && picks().length === 1);
    if (!(e.ctrlKey || e.metaKey || touch)) drop();
    box.checked = on;
    before = box;
    tally();
  });
  // A form's own reset would put back what the server had picked.
  document.addEventListener('reset', e => { if (e.target.id === 'place') { e.preventDefault(); drop(); } });
  document.addEventListener('keydown', e => { if (e.key === 'Escape' && !$('dialog[open]')) drop(); });

  // --- swiping ---
  // Where "which was better?" shows a card, swiping it presses the button on that side.
  let swipe = null, swiped = false;
  document.addEventListener('pointerdown', e => {
    swiped = false;
    const card = e.isPrimary && e.button === 0 && e.target.closest('.duel .other > a');
    swipe = card && matchMedia('(max-width: 620px)').matches ? { card, id: e.pointerId, x: e.clientX, at: e.timeStamp, by: 0 } : null;
  });
  const lean = (card, by, far) => {
    card.style.setProperty('--x', `${by}px`);
    // The whole pair shows who would win.
    const duel = card.closest('.duel');
    duel.classList.toggle('up', by > far);
    duel.classList.toggle('down', by < -far);
  };
  document.addEventListener('pointermove', e => {
    if (swipe?.id !== e.pointerId) return;
    swipe.by = e.clientX - swipe.x;
    if (!swiped && Math.abs(swipe.by) < 8) return;
    if (!swiped) { swiped = true; swipe.card.classList.add('held'); swipe.card.setPointerCapture(e.pointerId); }
    lean(swipe.card, swipe.by, 30);
  });
  const letGo = e => {
    if (swipe?.id !== e.pointerId) return;
    const { card, by, at } = swipe;
    swipe = null;
    card.classList.remove('held');
    // Either far enough, or a quick flick.
    if (e.type === 'pointerup' && (Math.abs(by) > 90 || (Math.abs(by) > 35 && e.timeStamp - at < 250))) {
      lean(card, Math.sign(by) * innerWidth, 0);
      undo = () => lean(card, 0, 0);
      $(`button[value=${by > 0 ? 'worse' : 'better'}]`, card.closest('.duel')).click();
    } else lean(card, 0, 0);
  };
  // The first time, the card leans both ways by itself to show what each does.
  const show = async root => {
    const card = $('.duel[data-show] .other > a', root);
    if (!card || localStorage.getItem('swiped') || !matchMedia('(max-width: 620px) and (prefers-reduced-motion: no-preference)').matches) return;
    localStorage.setItem('swiped', '1');
    let stop = false;
    card.closest('.duel').addEventListener('pointerdown', () => { stop = true; }, { once: true });
    for (const [by, wait] of [[0, 700], [75, 1100], [0, 350], [-75, 1100]]) {
      if (stop || !card.isConnected) return;
      lean(card, by, 30);
      await new Promise(r => setTimeout(r, wait));
    }
    if (!stop) lean(card, 0, 30);
  };
  document.addEventListener('pointerup', letGo);
  document.addEventListener('pointercancel', letGo);
  document.addEventListener('dragstart', e => { if (e.target.closest?.('.duel')) e.preventDefault(); });
  // Letting go of the card isn't a press on it.
  document.addEventListener('click', e => {
    if (swiped && e.target.closest('.duel .other > a')) { e.preventDefault(); e.stopPropagation(); }
    if (e.isTrusted) swiped = false;
  }, true);

  // --- dragging ---
  // The page already shows the new order, so the server only confirms it. Moves are sent one after
  // another, each with the version the last one led to. One that fails is taken back.
  let turn = Promise.resolve();
  let along = [], places = [];
  const ready = root => {
    show(root);
    tally();
    all('[data-zone]', root).forEach(i => { if (!i.value || i.value === 'UTC') i.value = Intl.DateTimeFormat().resolvedOptions().timeZone; });
    if (!window.Sortable) return;
    all('[data-lane]', root).forEach(el => { if (!el.sortable) lane(el); });
    all('[data-sort]', root).concat(root.matches?.('[data-sort]') ? [root] : []).forEach(el => {
      if (el.sortable) return;
      el.sortable = Sortable.create(el, {
        group: el.dataset.group || undefined,
        handle: el.dataset.handle || undefined,
        draggable: '[data-id]',
        animation: 120,
        delay: 150,
        delayOnTouchOnly: true,
        onStart: e => {
          const { item } = e;
          along = $(':checked', item) ? picks().map(i => i.closest('.tile')) : [item];
          along.forEach(t => t.classList.toggle('along', t !== item));
          places = all('.tiles').concat(e.from).map(l => [l, [...l.children]]);
        },
        onEnd: e => {
          const { item, from, to } = e;
          along.forEach(t => t.classList.remove('along'));
          if (along.length < 2 && from === to && e.oldDraggableIndex === e.newDraggableIndex) return;
          // Those that were picked with it go with it, in the order they had.
          const after = along.slice(along.indexOf(item) + 1);
          item.before(...along.slice(0, along.indexOf(item)));
          item.after(...after);
          const id = along.map(t => t.dataset.id).join(' ');
          const position = [...to.children].filter(c => c.matches('[data-id]')).indexOf(along[0]);
          const were = places;
          if (along.length > 1) drop();
          const left = $('[data-left]');
          if (left) left.textContent = all('.pool .tile').length.toLocaleString('en');
          turn = turn.then(async () => {
            undo = () => were.forEach(([l, c]) => l.append(...c));
            const values = { id, to: to.dataset.sort, position, version: version() };
            await htmx.ajax('POST', el.dataset.url, { values, target: 'body', swap: 'none' });
            undo = null;
          });
        },
      });
    });
  };
  // Between the lists of a month a line only changes lists. Where in it that is, the app decides,
  // and draws the month again. The lists that take what is being dragged are outlined.
  const lane = el => {
    let were = [];
    const mark = from => all('[data-lane]').forEach(l => l.classList.toggle('takes', l.dataset.takes.split(' ').includes(from)));
    el.sortable = Sortable.create(el, {
      group: { name: el.dataset.lane, put: el.dataset.takes.split(' ') },
      sort: false,
      draggable: '[data-id]',
      filter: 'input, button, .pop',
      preventOnFilter: false,
      animation: 120,
      delay: 150,
      delayOnTouchOnly: true,
      onStart: () => { were = [...el.children]; mark(el.dataset.lane); },
      onEnd: async ({ item, to }) => {
        mark('');
        if (to === el) return;
        const [title, season] = item.dataset.id.split('-');
        undo = () => el.append(...were);
        const values = { do: 'move', title, season, month: $('#month [name=month]').value, from: el.dataset.lane, to: to.dataset.lane };
        await htmx.ajax('POST', '/distrakt/do', { values, target: '#month', swap: 'innerHTML' });
        undo = null;
      },
    });
  };
  // A closed list beside the month opens when something is dragged onto its tab.
  document.addEventListener('dragenter', e => { const tab = e.target.closest?.('[data-opens]'); if (tab) $(`#${tab.htmlFor}`).checked = true; });
  ready(document);
})();
