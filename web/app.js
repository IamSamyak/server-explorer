const $ = (s) => document.querySelector(s);
const state = { path: '', history: [''], historyIndex: 0, selected: null, selectedPaths: new Set(), clipboard: null, items: [], sizeToken: 0, sortKey: 'name', sortDirection: 1 };
const sunIcon = '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="4"/><path d="M12 2v2m0 16v2M4.93 4.93l1.42 1.42m11.3 11.3 1.42 1.42M2 12h2m16 0h2M4.93 19.07l1.42-1.42m11.3-11.3 1.42-1.42"/></svg>';
const moonIcon = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M20.5 15.4A8.5 8.5 0 0 1 8.6 3.5 8.5 8.5 0 1 0 20.5 15.4Z"/></svg>';
function applyTheme(theme) {
  const dark = theme === 'dark';
  document.documentElement.dataset.theme = dark ? 'dark' : 'light';
  const toggle = $('#theme-toggle');
  toggle.innerHTML = dark ? sunIcon : moonIcon;
  toggle.title = dark ? 'Switch to light mode' : 'Switch to dark mode';
  toggle.setAttribute('aria-label', toggle.title);
}
let currentTheme = 'light';
try { currentTheme = localStorage.getItem('server-explorer-theme') === 'dark' ? 'dark' : 'light'; } catch {}
applyTheme(currentTheme);
const api = async (action, params = {}, options = {}) => {
  const url = new URL('/files/', location.origin); url.searchParams.set('action', action);
  for (const [k,v] of Object.entries(params)) url.searchParams.set(k, v);
  const res = await fetch(url, { credentials: 'same-origin', ...options });
  if (res.status === 401) { showLogin(); throw new Error('Sign in required'); }
  if (!res.ok) { let msg = `Request failed (${res.status})`; try { msg = (await res.json()).error || msg; } catch {} throw new Error(msg); }
  return res;
};
function showLogin() { $('#login').hidden = false; $('#explorer').hidden = true; }
function showExplorer(user) { $('#login').hidden = true; $('#explorer').hidden = false; $('#signed-user').textContent = user || ''; }
const esc = (s) => String(s).replace(/[&<>"']/g, (c) => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
const pretty = (n) => n == null ? '—' : n < 1024 ? `${n} B` : n < 1048576 ? `${(n/1024).toFixed(1)} KB` : n < 1073741824 ? `${(n/1048576).toFixed(1)} MB` : `${(n/1073741824).toFixed(2)} GB`;
function setPath(path, addHistory = true) {
  state.path = path.replace(/^\/+|\/+$/g, ''); state.selected = null; state.selectedPaths.clear(); updateCommands();
  if (addHistory) { state.history = state.history.slice(0, state.historyIndex + 1); state.history.push(state.path); state.historyIndex = state.history.length - 1; }
  loadFolder();
}
async function loadFolder() {
  $('#file-list').innerHTML = '<tr><td colspan="4" class="loading">Loading folder…</td></tr>';
  $('#preview-content').innerHTML = '<div class="empty-preview"><span>▧</span><p>Select a file to preview</p></div>';
  $('#download-selected').disabled = true;
  try {
    const data = await (await api('list', {path: state.path})).json(); state.items = data.items; updateCommands();
    const parts = state.path ? state.path.split('/') : [];
    $('#breadcrumbs').innerHTML = `<button data-path="">Server root</button>` + parts.map((p,i) => ` <i>›</i> <button data-path="${esc(parts.slice(0,i+1).join('/'))}">${esc(p)}</button>`).join('');
    $('#breadcrumbs').querySelectorAll('button').forEach(b => b.onclick = () => setPath(b.dataset.path));
    $('#address-input').value = state.path ? `/${state.path}` : '/';
    $('#status').textContent = `${data.count} item${data.count === 1 ? '' : 's'}`;
    renderItems();
    if (!parts.length) renderNav(data.items);
    loadFolderSizes(data.items, state.path);
  } catch (e) { showMessage(e.message); }
}
function renderItems() {
  const q = $('#search').value.trim().toLocaleLowerCase();
  const items = state.items.filter(x => !q || x.name.toLocaleLowerCase().includes(q)).slice().sort((a,b) => {
    if (a.kind === 'folder' && b.kind !== 'folder') return -1;
    if (b.kind === 'folder' && a.kind !== 'folder') return 1;
    let cmp = 0;
    if (state.sortKey === 'modified') cmp = (a.modified || 0) - (b.modified || 0);
    else if (state.sortKey === 'size') cmp = (a.size ?? -1) - (b.size ?? -1);
    else if (state.sortKey === 'type') cmp = String(a.type || '').localeCompare(String(b.type || ''));
    else cmp = a.name.localeCompare(b.name, undefined, {numeric:true, sensitivity:'base'});
    return cmp * state.sortDirection;
  });
  document.querySelectorAll('.sort-header').forEach(button => {
    button.dataset.direction = button.dataset.sort === state.sortKey ? (state.sortDirection === 1 ? 'ascending' : 'descending') : 'none';
    button.setAttribute('aria-sort', button.dataset.direction);
    button.querySelector('.sort-indicator')?.remove();
    if (button.dataset.sort === state.sortKey) button.insertAdjacentHTML('beforeend', `<span class="sort-indicator" aria-hidden="true">${state.sortDirection === 1 ? ' ↑' : ' ↓'}</span>`);
  });
  $('#file-list').innerHTML = items.length ? items.map(item => `<tr tabindex="0" data-path="${esc(item.path)}" data-kind="${item.kind}" class="${state.selectedPaths.has(item.path) ? 'selected' : ''} ${state.clipboard?.operation === 'cut' && state.clipboard.paths.includes(item.path) ? 'cut-pending' : ''}"><td><span class="file-icon ${item.kind}">${item.kind === 'folder' ? '📁' : item.kind === 'link' ? '↗' : iconFor(item.name)}</span><span class="filename">${esc(item.name)}</span></td><td>${item.modified ? new Date(item.modified * 1000).toLocaleString() : '—'}</td><td>${esc(item.type)}</td><td>${item.kind === 'folder' && item.size == null ? 'Scanning…' : item.size == null ? '—' : pretty(item.size)}</td></tr>`).join('') : '<tr><td colspan="4" class="empty-row">This folder is empty</td></tr>';
  $('#file-list').querySelectorAll('tr[data-path]').forEach(row => {
    row.onclick = e => selectItem(state.items.find(x => x.path === row.dataset.path), e.ctrlKey || e.metaKey);
    row.ondblclick = () => openItem(state.items.find(x => x.path === row.dataset.path));
    row.onkeydown = e => { if (e.key === 'Enter') row.ondblclick(); };
  });
}
async function loadFolderSizes(items, folderPath) {
  const token = ++state.sizeToken;
  const folders = items.filter(x => x.kind === 'folder');
  for (let start = 0; start < folders.length; start += 3) {
    if (token !== state.sizeToken || folderPath !== state.path) return;
    await Promise.all(folders.slice(start, start + 3).map(async item => {
      try {
        const size = await (await api('folder-size', {path:item.path})).json();
        if (token !== state.sizeToken || folderPath !== state.path) return;
        item.size = size.size;
        for (const row of $('#file-list').querySelectorAll('tr[data-path]')) {
          if (row.dataset.path === item.path) row.lastElementChild.textContent = pretty(item.size);
        }
      } catch (error) {
        if (token !== state.sizeToken || folderPath !== state.path) return;
        item.size = null;
        for (const row of $('#file-list').querySelectorAll('tr[data-path]')) {
          if (row.dataset.path === item.path) row.lastElementChild.textContent = 'Unavailable';
        }
      }
    }));
  }
}
function iconFor(name) { const ext = name.split('.').pop().toLowerCase(); return ['jpg','jpeg','png','gif','webp'].includes(ext) ? '▧' : ext === 'pdf' ? 'PDF' : ['js','ts','py','php','html','css','json','md','txt'].includes(ext) ? '▤' : '▱'; }
function selectItem(item, toggle = false) { if (!item) return; if (toggle) { state.selectedPaths.has(item.path) ? state.selectedPaths.delete(item.path) : state.selectedPaths.add(item.path); state.selected = item; } else { state.selectedPaths = new Set([item.path]); state.selected = item; } updateCommands(); renderItems(); if (!toggle && item.kind === 'file') preview(item); else if (!toggle) { $('.workspace').classList.remove('mobile-preview-open'); $('#preview-content').innerHTML = `<div class="meta-preview"><div class="large-icon">${item.kind === 'folder' ? '📁' : '↗'}</div><h3>${esc(item.name)}</h3><p>${esc(item.type)}</p></div>`; } }
function updateCommands() { const selected = state.items.filter(item => state.selectedPaths.has(item.path)); $('#download-selected').disabled = selected.length !== 1 || selected[0]?.kind !== 'file'; $('#open-selected').disabled = selected.length !== 1 || selected[0]?.kind === 'link'; $('#open-preview-file').disabled = !state.selected || state.selected.kind !== 'file'; $('#download-preview-file').disabled = !state.selected || state.selected.kind !== 'file'; $('#copy-selected').disabled = !selected.length; $('#cut-selected').disabled = !selected.length; $('#paste-items').disabled = !state.clipboard || !state.clipboard.paths.length; $('#clipboard-status').textContent = state.clipboard ? `${state.clipboard.paths.length} item${state.clipboard.paths.length === 1 ? '' : 's'} ${state.clipboard.operation === 'cut' ? 'cut' : 'copied'}` : ''; }
function openItem(item) {
  if (!item) return;
  if (item.kind === 'folder') { setPath(item.path); return; }
  if (item.kind !== 'file') return;
  const ext = item.name.split('.').pop().toLowerCase();
  const inlineTypes = ['jpg','jpeg','png','gif','webp','svg','pdf','txt','md','log','csv','json','xml','html','htm','css','js','ts','jsx','tsx','py','php','sh','yml','yaml','ini','conf','toml','sql','java','c','h','cpp','go','rs','properties','env'];
  const url = new URL('/files/', location.origin); url.searchParams.set('action', inlineTypes.includes(ext) ? 'preview' : 'download'); url.searchParams.set('path', item.path);
  if (!inlineTypes.includes(ext)) {
    const tab = window.open('', '_blank');
    if (tab) tab.document.write(`<!doctype html><meta charset="utf-8"><title>${esc(item.name)}</title><style>body{font:15px Segoe UI,Arial,sans-serif;margin:10vh auto;max-width:560px;padding:24px;color:#202124}a{display:inline-block;margin-top:12px;padding:10px 16px;background:#176bc0;color:#fff;text-decoration:none;border-radius:6px}</style><h2>This file type can’t be previewed in the browser</h2><p>${esc(item.name)}</p><a href="${esc(url.href)}">Download file</a>`);
    return;
  }
  window.open(url, '_blank', 'noopener');
}
function setClipboard(operation) { const paths = state.items.filter(item => state.selectedPaths.has(item.path)).map(item => item.path); if (!paths.length) return; state.clipboard = {operation, paths}; updateCommands(); renderItems(); showMessage(`${paths.length} item${paths.length === 1 ? '' : 's'} ${operation === 'cut' ? 'ready to move' : 'copied'}. Browse to a destination and choose Paste.`); }
async function pasteItems() { if (!state.clipboard) return; const clipboard = state.clipboard; try { await api('clipboard', {}, {method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({...clipboard,destination:state.path})}); if (clipboard.operation === 'cut') state.clipboard = null; showMessage(`${clipboard.operation === 'cut' ? 'Moved' : 'Copied'} ${clipboard.paths.length} item${clipboard.paths.length === 1 ? '' : 's'}.`); updateCommands(); loadFolder(); } catch (error) { showMessage(error.message); } }
async function preview(item) {
  $('#preview-pane').classList.remove('collapsed'); $('.workspace').classList.remove('preview-hidden');
  if (matchMedia('(max-width: 680px)').matches) $('.workspace').classList.add('mobile-preview-open');
  $('#open-preview-file').disabled = item.kind !== 'file';
  $('#download-preview-file').disabled = item.kind !== 'file';
  $('#preview-content').innerHTML = '<div class="loading">Loading preview…</div>';
  const url = new URL('/files/', location.origin); url.searchParams.set('action', 'preview'); url.searchParams.set('path', item.path);
  const ext = item.name.split('.').pop().toLowerCase();
  try {
    const res = await fetch(url, {credentials:'same-origin'}); if (res.status === 401) return showLogin();
    if (!res.ok) { let message = 'Preview unavailable'; try { message = (await res.json()).error || message; } catch {} $('#preview-content').innerHTML = `<div class="empty-preview"><span>▱</span><p>${esc(message)}</p><button class="subtle" id="preview-download">Download file</button></div>`; $('#preview-download').onclick = () => download(item); return; }
    const blob = await res.blob(); const objectUrl = URL.createObjectURL(blob);
    if (blob.type.startsWith('image/')) $('#preview-content').innerHTML = `<img class="image-preview" src="${objectUrl}" alt="${esc(item.name)}">`;
    else if (blob.type === 'application/pdf') $('#preview-content').innerHTML = `<iframe class="pdf-preview" src="${objectUrl}" title="${esc(item.name)}"></iframe>`;
    else { const text = await blob.text(); $('#preview-content').innerHTML = `<div class="text-preview"><div class="code-head">${esc(item.name)} <button class="subtle" id="text-download">⇩ Download</button></div><pre>${esc(text.slice(0,120000))}${text.length > 120000 ? '\n… Preview truncated. Download to see the full file.' : ''}</pre></div>`; $('#text-download').onclick = () => download(item); }
  } catch { $('#preview-content').innerHTML = '<div class="empty-preview"><p>Could not load preview.</p></div>'; }
}
function download(item) { const url = new URL('/files/', location.origin); url.searchParams.set('action','download'); url.searchParams.set('path', item.path); const a = document.createElement('a'); a.href = url; a.download = item.name; document.body.append(a); a.click(); a.remove(); }
function renderNav(items) { const roots = items.filter(x => x.kind === 'folder'); $('#nav-tree').innerHTML = roots.map(x => `<button class="nav-item" data-path="${esc(x.path)}"><span>📁</span>${esc(x.name)}</button>`).join(''); $('#nav-tree').querySelectorAll('button').forEach(b => b.onclick = () => setPath(b.dataset.path)); }
function showMessage(message) { $('#message').textContent = message; $('#message').hidden = false; }
function uploadOne(file, path, onProgress) {
  return new Promise((resolve, reject) => {
    const url = new URL('/files/upload', location.origin); url.searchParams.set('path', path);
    const xhr = new XMLHttpRequest(); xhr.open('POST', url); xhr.withCredentials = true;
    xhr.upload.onprogress = event => { if (event.lengthComputable) onProgress(event.loaded, event.total); };
    xhr.onload = () => {
      let data = {}; try { data = JSON.parse(xhr.responseText); } catch {}
      if (xhr.status >= 200 && xhr.status < 300) resolve(data);
      else if (xhr.status === 401) { showLogin(); reject(new Error('Sign in required')); }
      else reject(new Error(data.error || `Upload failed (${xhr.status})`));
    };
    xhr.onerror = () => reject(new Error('Upload connection failed'));
    const form = new FormData(); form.append('file', file, file.name); xhr.send(form);
  });
}
async function uploadFiles(fileList) {
  const files = Array.from(fileList || []); if (!files.length) return;
  $('#upload-progress').hidden = false; $('#message').hidden = true;
  const total = files.reduce((sum, file) => sum + file.size, 0); let completed = 0;
  try {
    for (let index = 0; index < files.length; index++) {
      const file = files[index];
      $('#upload-label').textContent = `Uploading ${index + 1}/${files.length}: ${file.name}`;
      await uploadOne(file, state.path, loaded => {
        const percent = total ? Math.round(((completed + loaded) / total) * 100) : 100;
        $('#upload-meter').value = percent;
      });
      completed += file.size; $('#upload-meter').value = total ? Math.round(completed / total * 100) : 100;
    }
    showMessage(`Uploaded ${files.length} file${files.length === 1 ? '' : 's'}. Existing files were left unchanged.`);
    loadFolder();
  } catch (error) { showMessage(error.message); }
  finally { $('#upload-label').textContent = 'Upload complete'; setTimeout(() => { $('#upload-progress').hidden = true; $('#upload-meter').value = 0; }, 1800); }
}
$('#login-form').onsubmit = async e => { e.preventDefault(); const formEl = e.currentTarget; const form = new FormData(formEl); $('#login-error').textContent = ''; try { const res = await api('login', {}, {method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({username:form.get('username'),password:form.get('password')})}); const data = await res.json(); formEl.reset(); showExplorer(data.user); setPath(''); } catch (err) { $('#login-error').textContent = err.message; } };
$('#signout').onclick = async () => { await api('logout', {}, {method:'POST'}); showLogin(); };
$('#theme-toggle').onclick = () => {
  currentTheme = currentTheme === 'dark' ? 'light' : 'dark';
  applyTheme(currentTheme);
  try { localStorage.setItem('server-explorer-theme', currentTheme); } catch {}
};
$('#search').oninput = renderItems;
$('#refresh').onclick = () => loadFolder();
$('#up').onclick = () => setPath(state.path.split('/').slice(0,-1).join('/'));
$('#back').onclick = () => { if(state.historyIndex > 0) { state.historyIndex--; state.path = state.history[state.historyIndex]; loadFolder(); } };
$('#forward').onclick = () => { if(state.historyIndex < state.history.length-1) { state.historyIndex++; state.path = state.history[state.historyIndex]; loadFolder(); } };
$('#address-input').onkeydown = e => { if(e.key === 'Enter') setPath(e.currentTarget.value); };
$('#download-selected').onclick = () => state.selected?.kind === 'file' && download(state.selected);
$('#open-selected').onclick = () => openItem(state.selected);
$('#open-preview-file').onclick = () => openItem(state.selected);
$('#download-preview-file').onclick = () => state.selected?.kind === 'file' && download(state.selected);
document.querySelectorAll('.sort-header').forEach(button => button.onclick = () => {
  if (state.sortKey === button.dataset.sort) state.sortDirection *= -1;
  else { state.sortKey = button.dataset.sort; state.sortDirection = 1; }
  renderItems();
});
$('#copy-selected').onclick = () => setClipboard('copy');
$('#cut-selected').onclick = () => setClipboard('cut');
$('#paste-items').onclick = pasteItems;
$('#close-preview').onclick = () => { $('#preview-pane').classList.add('collapsed'); $('.workspace').classList.add('preview-hidden'); $('.workspace').classList.remove('mobile-preview-open'); };
const resizer = $('#preview-resizer');
resizer.addEventListener('pointerdown', e => {
  if (matchMedia('(max-width: 1050px)').matches) return;
  e.preventDefault(); resizer.setPointerCapture(e.pointerId); document.body.classList.add('resizing-preview');
  const move = event => { const width = Math.max(240, Math.min(620, window.innerWidth - event.clientX)); $('.workspace').style.setProperty('--preview-width', `${width}px`); };
  const end = () => { document.body.classList.remove('resizing-preview'); resizer.removeEventListener('pointermove', move); resizer.removeEventListener('pointerup', end); resizer.removeEventListener('pointercancel', end); };
  resizer.addEventListener('pointermove', move); resizer.addEventListener('pointerup', end); resizer.addEventListener('pointercancel', end);
});
resizer.addEventListener('keydown', e => { if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return; const width = parseInt(getComputedStyle($('.workspace')).getPropertyValue('--preview-width')) || 300; $('.workspace').style.setProperty('--preview-width', `${Math.max(240,Math.min(620,width + (e.key === 'ArrowLeft' ? 20 : -20)))}px`); e.preventDefault(); });
$('#upload-button').onclick = () => $('#upload-input').click();
$('#upload-input').onchange = e => { uploadFiles(e.currentTarget.files); e.currentTarget.value = ''; };
$('#new-folder').onclick = () => {
  $('#folder-parent').textContent = state.path ? `/${state.path}` : 'Server root';
  $('#folder-name').value = ''; $('#folder-error').textContent = ''; $('#folder-dialog').showModal(); $('#folder-name').focus();
};
$('#cancel-folder').onclick = () => $('#folder-dialog').close();
$('#folder-form').onsubmit = async e => {
  e.preventDefault(); const name = $('#folder-name').value.trim();
  try {
    await api('create-folder', {}, {method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({path:state.path,name})});
    $('#folder-dialog').close(); showMessage(`Created folder “${name}”.`); loadFolder();
  } catch (error) { $('#folder-error').textContent = error.message; }
};
const workspace = $('.workspace');
workspace.addEventListener('dragenter', e => { if (Array.from(e.dataTransfer?.types || []).includes('Files')) { e.preventDefault(); $('#drop-overlay').hidden = false; } });
workspace.addEventListener('dragover', e => { if (Array.from(e.dataTransfer?.types || []).includes('Files')) e.preventDefault(); });
workspace.addEventListener('dragleave', e => { if (!workspace.contains(e.relatedTarget)) $('#drop-overlay').hidden = true; });
workspace.addEventListener('drop', e => { if (Array.from(e.dataTransfer?.types || []).includes('Files')) { e.preventDefault(); $('#drop-overlay').hidden = true; uploadFiles(e.dataTransfer.files); } });
document.querySelector('.nav-item[data-path=""]').onclick = () => setPath('');
document.addEventListener('keydown', e => { if (e.target.matches('input,textarea,[contenteditable="true"]')) return; if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'c') { e.preventDefault(); setClipboard('copy'); } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'x') { e.preventDefault(); setClipboard('cut'); } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'v') { e.preventDefault(); pasteItems(); } });
let installPrompt = null;
const installButton = $('#install-app');
const installHelp = $('#install-help');
if (window.matchMedia('(display-mode: standalone)').matches || window.navigator.standalone) installButton.hidden = true;
window.addEventListener('beforeinstallprompt', event => { event.preventDefault(); installPrompt = event; installButton.hidden = false; });
window.addEventListener('appinstalled', () => { installPrompt = null; installButton.hidden = true; });
installButton.onclick = async () => {
  if (installPrompt) {
    installPrompt.prompt();
    const result = await installPrompt.userChoice;
    if (result.outcome === 'accepted') installButton.hidden = true;
    installPrompt = null;
    return;
  }
  const helpText = $('#install-help-text');
  helpText.textContent = /iPhone|iPad|iPod/i.test(navigator.userAgent)
    ? 'In Safari, tap Share, then Add to Home Screen.'
    : 'Open your browser menu (⋮ in Chrome) and choose Install app or Add to Home screen.';
  installHelp.showModal();
};
if ('serviceWorker' in navigator && location.protocol === 'https:') navigator.serviceWorker.register('/files/sw.js', {scope:'/files/'}).catch(() => {});
(async () => { try { const data = await (await api('session')).json(); if (data.authenticated) { showExplorer(data.user); setPath(''); } else showLogin(); } catch { showLogin(); } })();
