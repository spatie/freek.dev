if (document.body.classList.contains('admin')) {
  const dialog = document.querySelector('#admin-confirm');
  let pending;
  let submitter;

  dialog.addEventListener('close', () => {
    if (dialog.returnValue === 'confirm' && pending) {
      pending.dataset.confirmed = 'true';
      pending.requestSubmit(submitter);
    }
    pending = null;
  });

  document.addEventListener('submit', event => {
    const form = event.target;
    if (form.method !== 'post' || form.getAttribute('method') === 'dialog') return;
    if (form.dataset.confirm && form.dataset.confirmed !== 'true') {
      event.preventDefault();
      pending = form;
      submitter = event.submitter;
      document.querySelector('#confirm-description').textContent = form.dataset.confirm;
      dialog.returnValue = '';
      dialog.showModal();
      return;
    }
    if (form.dataset.submitting) { event.preventDefault(); return; }
    form.dataset.submitting = 'true';
    // Preserve the clicked button's name/value (create-and-schedule) before disabling it.
    if (event.submitter?.name) {
      const intent = document.createElement('input');
      intent.type = 'hidden';
      intent.name = event.submitter.name;
      intent.value = event.submitter.value;
      form.appendChild(intent);
    }
    for (const button of form.querySelectorAll('button[type=submit]')) button.disabled = true;
    if (event.submitter) { event.submitter.dataset.label = event.submitter.textContent; event.submitter.disabled = true; event.submitter.textContent = 'Working…'; }
  });

  window.addEventListener('pageshow', () => {
    for (const form of document.querySelectorAll('[data-submitting]')) {
      delete form.dataset.submitting;
      delete form.dataset.confirmed;
      for (const button of form.querySelectorAll('button[type=submit]')) button.disabled = false;
      for (const button of form.querySelectorAll('[data-label]')) button.textContent = button.dataset.label;
    }
  });

  const rows = [...document.querySelectorAll('[data-row-select]')];
  const all = document.querySelector('[data-select-all]');
  const bulk = document.querySelector('[data-bulk-button]');
  function updateSelection() {
    const count = rows.filter(row => row.checked).length;
    if (bulk) { bulk.disabled = !count; bulk.textContent = count ? `Delete selected (${count})` : 'Delete selected'; }
    if (all) { all.checked = count > 0 && count === rows.length; all.indeterminate = count > 0 && count < rows.length; }
  }
  all?.addEventListener('change', () => { for (const row of rows) row.checked = all.checked; updateSelection(); });
  for (const row of rows) row.addEventListener('change', updateSelection);

  const record = document.querySelector('[data-record-form]');
  record?.addEventListener('keydown', event => {
    if ((event.metaKey || event.ctrlKey) && event.key === 'Enter') { event.preventDefault(); record.requestSubmit(); }
  });

  async function request(url, data) {
    const response = await fetch(url, { method: 'POST', headers: { Accept: 'application/json', 'Content-Type': 'application/x-www-form-urlencoded' }, body: new URLSearchParams(data) });
    if (!response.ok) throw new Error('Request failed');
    return response.json();
  }

  const tweetUrl = document.querySelector('#shared_tweet_url');
  const author = document.querySelector('#shared_tweet_author');
  const tweetText = document.querySelector('#shared_tweet_text');
  const original = document.querySelector('#original_content');
  function tweetState() {
    if (!tweetUrl) return;
    const hasTweet = Boolean(tweetUrl.value.trim());
    author.closest('.admin-field').hidden = !hasTweet;
    tweetText.closest('.admin-field').hidden = !hasTweet;
    original.disabled = hasTweet;
    if (hasTweet) original.checked = false;
  }
  tweetState();
  tweetUrl?.addEventListener('input', () => { author.value = ''; tweetText.value = ''; tweetState(); });
  for (const input of document.querySelectorAll('[data-attachment]')) {
    input.addEventListener('change', async () => {
      const file = input.files[0];
      if (!file) return;
      const feedback = document.querySelector(`[data-upload-feedback="${input.dataset.attachment}"]`);
      if (file.size > 10 * 1024 * 1024) { feedback.textContent = 'Choose a file smaller than 10 MB.'; input.value = ''; return; }
      const data = new FormData();
      data.append('file', file);
      data.append('_token', record.querySelector('[name=_token]').value);
      input.disabled = true;
      feedback.textContent = 'Uploading…';
      try {
        const response = await fetch('/admin/attachments', { method: 'POST', headers: { Accept: 'application/json' }, body: data });
        if (!response.ok) throw new Error('Upload failed');
        const attachment = await response.json();
        const editor = document.getElementById(input.dataset.attachment);
        const label = file.name.replace(/[\[\]\\]/g, '');
        editor.setRangeText(`${attachment.image ? '!' : ''}[${label}](${attachment.url})`, editor.selectionStart, editor.selectionEnd, 'end');
        feedback.textContent = 'Attachment inserted. Save the record to keep the link.';
      } catch { feedback.textContent = 'Upload failed. Choose a PNG, JPEG, GIF, WebP or PDF and try again.'; }
      finally { input.disabled = false; input.value = ''; }
    });
  }
  document.querySelector('[data-load-tweet]')?.addEventListener('click', async event => {
    const button = event.currentTarget;
    const feedback = document.querySelector('[data-tweet-feedback]');
    button.disabled = true;
    button.textContent = 'Loading…';
    feedback.textContent = '';
    try {
      const url = tweetUrl.value;
      const data = await request('/admin/load-tweet', { shared_tweet_url: url, _token: record.querySelector('[name=_token]').value });
      if (url !== tweetUrl.value) return;
      author.value = data.shared_tweet_author;
      tweetText.value = data.shared_tweet_text;
      const title = document.querySelector('#title');
      if (!title.value) title.value = `A thought from ${data.shared_tweet_author}`;
      feedback.textContent = 'Tweet loaded. Review the author and text before saving.';
    } catch {
      feedback.textContent = 'The tweet could not be loaded. Check the URL or enter the author and tweet text below.';
    } finally { button.disabled = false; button.textContent = 'Load tweet'; }
  });

  for (const button of document.querySelectorAll('[data-preview]')) {
    button.addEventListener('click', async () => {
      const output = document.querySelector(`[data-preview-output="${button.dataset.preview}"]`);
      if (!output.hidden) { output.hidden = true; button.textContent = 'Preview'; return; }
      button.disabled = true;
      try {
        const data = await request('/admin/markdown-preview', { text: document.getElementById(button.dataset.preview).value, _token: record.querySelector('[name=_token]').value });
        // Untrusted editorial HTML stays in an opaque, scriptless preview document.
        output.srcdoc = `<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src https: data:"><style>body{font:16px/1.65 system-ui;padding:16px;color:#172033}img{max-width:100%}</style>${data.html}`;
        output.hidden = false;
        button.textContent = 'Hide preview';
      } catch { button.textContent = 'Preview failed — retry'; }
      finally { button.disabled = false; }
    });
  }
}
