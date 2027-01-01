// The packaged manual runs this same script from a local file, without a server.
(() => {
  const panel = document.getElementById('manual-search');
  const topics = document.getElementById('manual-topics');
  if (!panel || !topics) return;

  // Use the displayed text so search and the manual never need separate indexes.
  const entries = Array.from(document.querySelectorAll('section[id] > :is(h2, h3)'), heading => {
    const id = heading.id || heading.parentElement.id;
    const title = heading.textContent.trim();
    let body = ' ' + (heading.dataset.search || '');
    for (let next = heading.nextElementSibling; next && !next.matches('h2,h3'); next = next.nextElementSibling) {
      body += ' ' + next.textContent;
    }
    return { id, title, heading: title.toLowerCase(), text: (title + body).toLowerCase() };
  });

  panel.innerHTML = '<label for="manual-query">Search the manual</label>' +
    '<input id="manual-query" type="search" placeholder="Try “voiceover”" autocomplete="off">' +
    '<div role="status"></div><nav aria-label="Matching topics"></nav>';
  const input = panel.querySelector('input');
  const status = panel.querySelector('[role="status"]');
  const results = panel.querySelector('nav');
  function search() {
    const query = input.value.trim().toLowerCase();
    results.replaceChildren();
    topics.hidden = !!query;
    status.textContent = '';
    results.hidden = !query;
    if (!query) return;
    const words = query.split(/\s+/);
    const score = entry => Number(entry.heading === query) * 8 + Number(entry.heading.includes(query)) * 4 +
      Number(words.every(word => entry.heading.includes(word))) * 2 +
      Number(entry.text.includes(query));
    const matches = entries.filter(entry => words.every(word => entry.text.includes(word)))
      .sort((a, b) => score(b) - score(a));
    status.textContent = matches.length ? matches.length + (matches.length === 1 ? ' topic' : ' topics')
      : 'No matching topics. Try a shorter term.';
    for (const {id, title} of matches) {
      const link = document.createElement('a');
      link.href = '#' + id;
      link.textContent = title;
      results.append(link);
    }
  }
  input.addEventListener('input', search);
  input.addEventListener('keydown', event => {
    if (event.isComposing) return;
    if (event.key === 'Enter') results.firstElementChild?.click();
    if (event.key === 'Escape') {
      input.value = '';
      search();
    }
  });
  search();
  panel.hidden = false;
})();
