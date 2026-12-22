// Only what a server can't do: dragging, copying, passkeys, and opening a panel over the page.
(() => {
  const $ = (s, el = document) => el.querySelector(s);
  const all = (s, el = document) => [...el.querySelectorAll(s)];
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
  document.addEventListener('htmx:configRequest', e => { e.detail.headers['X-CSRF'] = csrf(); });
  document.addEventListener('htmx:afterSwap', e => {
    const d = e.target.closest?.('dialog');
    if (d && !d.open) d.showModal();
  });
  document.addEventListener('htmx:load', e => ready(e.target));
  document.addEventListener('htmx:responseError', e => {
    const page = new DOMParser().parseFromString(e.detail.xhr.responseText, 'text/html');
    say($('[data-message]', page)?.textContent || 'That didn’t work. Please try again.', true);
  });
  document.addEventListener('htmx:sendError', () => say('The server can’t be reached.', true));
  document.addEventListener('say', e => say(e.detail.value ?? e.detail));

  document.addEventListener('click', async e => {
    const d = e.target.closest('dialog');
    if (d && (e.target === d || e.target.closest('[data-close]'))) { e.preventDefault(); d.close(); d.replaceChildren(); return; }
    const copy = e.target.closest('[data-copy]');
    if (copy) {
      const from = $(copy.dataset.copy);
      try {
        await navigator.clipboard.writeText(from.value ?? from.textContent);
        copy.classList.add('done');
        copy.textContent = 'Copied';
      } catch { from.select?.(); say('Copying isn’t allowed here. Select the text and copy it yourself.', true); }
    }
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
      else if (e.name !== 'NotAllowedError' && e.name !== 'AbortError') say(e.message, true);
    }
    button.disabled = false;
  };

  // --- dragging ---
  // A list with data-sort sends its new order through the form it is in. The buttons in that form
  // do the same without dragging.
  const ready = root => {
    all('[data-zone]', root).forEach(i => { if (!i.value || i.value === 'UTC') i.value = Intl.DateTimeFormat().resolvedOptions().timeZone; });
    if (!window.Sortable) return;
    all('[data-sort]', root).concat(root.matches?.('[data-sort]') ? [root] : []).forEach(el => {
      if (el.sortable) return;
      el.sortable = Sortable.create(el, {
        group: el.dataset.group || undefined,
        handle: el.dataset.handle || undefined,
        draggable: '[data-id]',
        animation: 120,
        delay: 150,
        delayOnTouchOnly: true,
        onEnd: e => {
          if (e.from === e.to && e.oldDraggableIndex === e.newDraggableIndex) return;
          const values = { id: e.item.dataset.id, to: e.to.dataset.sort, position: e.newDraggableIndex, version: $('[data-version]')?.dataset.version ?? '' };
          htmx.ajax('POST', el.dataset.url, { values, target: el.dataset.target || 'body', swap: 'outerHTML' });
        },
      });
    });
  };
  ready(document);
})();
