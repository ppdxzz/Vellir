(() => {
  'use strict';
  const root = document.documentElement;
  const $ = selector => document.querySelector(selector);
  const all = selector => document.querySelectorAll(selector);
  const releases = 'https://github.com/ppdxzz/Vellir/releases';
  const assets = './assets/screenshots/';
  const viewer = $('#viewer');
  const systemDark = matchMedia('(prefers-color-scheme: dark)');
  const query = new URLSearchParams(location.search);

  function stored(key) {
    try { return localStorage.getItem(key); } catch { return null; }
  }
  function remember(key, value) {
    try { localStorage.setItem(key, value); } catch { /* Private browsing. */ }
  }

  let lang = (query.get('lang') || stored('vellir_lang')) === 'en' ? 'en' : 'zh';
  let theme = stored('vellir_mode') || (systemDark.matches ? 'dark' : 'light');
  let scene = 'journal';
  let mode = 'preview';
  let panel = 'settings';
  let downloadTag = '';
  const t = (zh, en) => lang === 'zh' ? zh : en;
  const titleZh = document.title;
  const description = $('meta[name="description"]');
  const descriptionZh = description.content;
  const labels = [...all('[data-en]')].map(el => [el, el.textContent]);
  const aria = [...all('[data-label]')].map(el => [el, el.getAttribute('aria-label')]);

  function showImage(id, name, alt) {
    const img = document.getElementById(id);
    const url = assets + name + '-' + lang + '.png';
    img.alt = alt;
    img.closest('a').href = url;
    if (img.getAttribute('src') !== url) img.src = url;
  }

  function renderScene() {
    const source = mode === 'source';
    const name = source ? scene + '-source' : scene === 'journal' && theme === 'dark' ? 'night' : scene;
    const titles = {
      journal: t('海岸观察日志与工作区文件树', 'Coastal journal and workspace file tree'),
      table: t('潮位数据表和文稿大纲', 'Tide readings and document outline'),
      code: t('Rust 代码与 Mermaid 流程图', 'Rust code and a Mermaid flowchart'),
    };
    const captions = {
      journal: t('在同一页里查看双链、提示块和表格。切到源码，看看背后的 Markdown。',
        'See wikilinks, a callout and a table together. Switch to Source to see the Markdown.'),
      table: t('直接编辑单元格，用 Tab 切换位置。工具栏的 L、C、R 分别让整列左对齐、居中或右对齐。',
        'Edit cells in place and move with Tab. L, C and R align the whole column.'),
      code: t('深色页面配独立代码主题。Rust 高亮与 Mermaid 流程图都在本地渲染。',
        'A dark page with an independent code theme. Rust highlighting and Mermaid diagrams render locally.'),
    };
    const sourceCaptions = {
      journal: t('双链、提示块、任务列表，都保存在这份 Markdown 文件里。',
        'Wikilinks, callouts and tasks live in the same Markdown file.'),
      table: t('分隔行里的冒号决定列对齐，预览中调整列格式会同步修改这里的标记。',
        'Colons in the separator row set alignment. Formatting a column in Preview updates this line.'),
      code: t('用 rust 和 mermaid 标明代码块类型，切换到即时预览查看渲染效果。',
        'The rust and mermaid fence labels tell Live Preview how to render each block.'),
    };
    showImage('showcase-img', name, titles[scene] + (source ? t(' · 源码', ' · Source') : t(' · 即时预览', ' · Live Preview')));
    $('#scene-caption').textContent = source ? sourceCaptions[scene] : captions[scene];
  }

  function renderPanel() {
    const alt = {
      settings: t('编辑器偏好设置中的两种保存选项', 'Auto-Save and Save When Switching Tabs in Preferences'),
      appearance: t('分别选择浅色、深色和代码主题', 'Choosing light, dark and code themes'),
      export: t('选择 PDF 纸张、边距、目录和书签', 'PDF paper size, margins, contents and bookmarks'),
    };
    showImage('panel-img', panel, alt[panel]);
  }

  function renderTheme() {
    root.dataset.theme = theme;
    const dark = theme === 'dark';
    const toggle = $('#theme-toggle');
    toggle.setAttribute('aria-label', dark ? t('切换浅色模式', 'Use light mode') : t('切换深色模式', 'Use dark mode'));
    toggle.querySelector('use').setAttribute('href', dark ? '#sun' : '#moon');
    renderScene();
  }

  function renderDownloads() {
    const ready = Boolean(downloadTag);
    const base = releases + '/download/' + downloadTag + '/';
    all('[data-build]').forEach(card => {
      const filename = 'Vellir-' + downloadTag + '-' + card.dataset.build;
      const button = card.querySelector('a');
      button.href = ready ? base + filename : releases;
      button.textContent = ready ? t('下载 .', 'Download .') + filename.split('.').pop() + ' ↓' : 'GitHub Releases ↗';
      button.setAttribute('aria-label', button.textContent + ' · ' + card.querySelector('h3').textContent);
    });
    $('#checksums').hidden = !ready;
    $('#checksums').href = ready ? base + 'SHA256SUMS.txt' : releases;
  }

  async function checkRelease() {
    try {
      const res = await fetch('https://api.github.com/repos/ppdxzz/Vellir/releases/latest', {
        referrerPolicy: 'no-referrer', credentials: 'omit',
      });
      if (!res.ok) return;
      const release = await res.json();
      const tag = release.tag_name;
      if (release.draft || release.prerelease || !/^v\d+\.\d+\.\d+$/.test(tag)) return;
      // Keep the Releases links until all desktop packages and checksums are available.
      const names = new Set(release.assets.filter(file => file.state === 'uploaded' && file.size > 0).map(file => file.name));
      const packages = [...all('[data-build]')].map(card => 'Vellir-' + tag + '-' + card.dataset.build);
      if (!names.has('SHA256SUMS.txt') || !packages.every(file => names.has(file))) return;
      downloadTag = tag;
      renderDownloads();
    } catch { /* Keep the Releases link when offline or rate-limited. */ }
  }

  function renderLang() {
    root.lang = t('zh-CN', 'en');
    document.title = t(titleZh, 'Vellir — Local Markdown editor for macOS and Windows');
    description.content = t(descriptionZh, 'Edit local Markdown files with live preview, tables, workspace search and session restore. Export PDFs and standalone HTML offline.');
    for (const [el, zh] of labels) el.textContent = t(zh, el.dataset.en);
    for (const [el, zh] of aria) el.setAttribute('aria-label', t(zh, el.dataset.label));
    $('#lang-toggle').textContent = t('English', '简体中文');
    $('#lang-toggle').lang = t('en', 'zh-CN');
    renderTheme();
    renderPanel();
    renderDownloads();
  }

  for (const group of all('[role="group"]')) {
    const buttons = group.querySelectorAll('button');
    group.addEventListener('click', e => {
      const button = e.target.closest('button');
      if (!button) return;
      buttons.forEach(item => item.setAttribute('aria-pressed', String(button === item)));
      if (button.dataset.panel) {
        panel = button.dataset.panel;
        renderPanel();
      } else {
        scene = button.dataset.scene || scene;
        mode = button.dataset.mode || mode;
        renderScene();
      }
    });
  }

  all('[data-zoom]').forEach(trigger => trigger.addEventListener('click', event => {
    if (event.metaKey || event.ctrlKey || event.shiftKey || typeof viewer.showModal !== 'function') return;
    event.preventDefault();
    const img = document.getElementById(trigger.dataset.zoom);
    const enlarged = viewer.querySelector('img');
    enlarged.src = img.src;
    enlarged.alt = img.alt;
    viewer.showModal();
    enlarged.parentElement.scrollTo(0, 0);
  }));
  viewer.addEventListener('click', event => {
    if (event.target === viewer || event.target.tagName === 'IMG') viewer.close();
  });

  $('#theme-toggle').addEventListener('click', () => {
    theme = theme === 'light' ? 'dark' : 'light';
    remember('vellir_mode', theme);
    renderTheme();
  });
  $('#lang-toggle').addEventListener('click', () => {
    lang = t('en', 'zh');
    remember('vellir_lang', lang);
    const url = new URL(location.href);
    url.searchParams.set('lang', lang);
    if (location.protocol !== 'file:') history.replaceState(null, '', url);
    renderLang();
  });
  renderLang();
  checkRelease();
})();
