const root = document.documentElement;
const darkScheme = matchMedia("(prefers-color-scheme: dark)");
const narrowWindow = matchMedia("(width <= 750px)");
const RESULT_LIMIT = 60;
const AUTO_COLLAPSE_WIDTH = 900;

function readSetting(key) {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function storeSetting(key, value) {
  try {
    localStorage.setItem(key, value);
  } catch {}
}

function removeSetting(key) {
  try {
    localStorage.removeItem(key);
  } catch {}
}

const themeToggle = document.querySelector(".theme-toggle");
const THEME_CHOICES = ["system", "light", "dark"];
const THEME_CHOICE_NAMES = { system: "follows the system", light: "light", dark: "dark" };

function findNextThemeChoice(choice) {
  return THEME_CHOICES[(THEME_CHOICES.indexOf(choice) + 1) % THEME_CHOICES.length];
}

function showTheme(choice) {
  const nextChoice = findNextThemeChoice(choice);
  root.dataset.themeChoice = choice;
  root.dataset.theme = choice === "system" ? (darkScheme.matches ? "dark" : "light") : choice;
  const label = `Theme: ${THEME_CHOICE_NAMES[choice]}. Switch to ${nextChoice === "system" ? "following the system" : nextChoice}`;
  themeToggle.setAttribute("aria-label", label);
  themeToggle.title = label;
}

showTheme(root.dataset.themeChoice ?? "system");
themeToggle.addEventListener("click", () => {
  const choice = findNextThemeChoice(root.dataset.themeChoice);
  if (choice === "system") removeSetting("theme");
  else storeSetting("theme", choice);
  showTheme(choice);
});
darkScheme.addEventListener("change", () => {
  if (root.dataset.themeChoice === "system") showTheme("system");
});

const rail = document.querySelector(".rail");
const railToggle = document.querySelector(".rail-toggle");
const railToggleIcon = document.querySelector(".rail-toggle-icon");
const railTabs = document.querySelector(".rail-tabs");
const docsPath = rail ? new URL(rail.dataset.docsUrl).pathname : "";

function showRail(state) {
  root.dataset.rail = state;
  const isExpanded = state === "expanded";
  railToggleIcon.textContent = isExpanded || narrowWindow.matches ? "menu_open" : "menu";
  railToggle.setAttribute("aria-expanded", String(isExpanded));
  railToggle.setAttribute("aria-label", isExpanded ? "Collapse navigation" : "Expand navigation");
}

function followWindowWidth() {
  if (readSetting("rail") !== null) return;
  showRail(innerWidth > AUTO_COLLAPSE_WIDTH ? "expanded" : "collapsed");
}

if (rail) {
  showRail(root.dataset.rail);
  railToggle.addEventListener("click", () => {
    if (narrowWindow.matches) return;
    const state = root.dataset.rail === "expanded" ? "collapsed" : "expanded";
    storeSetting("rail", state);
    showRail(state);
  });
  addEventListener("resize", followWindowWidth);
  narrowWindow.addEventListener("change", () => {
    showRail(root.dataset.rail);
    if (!narrowWindow.matches && rail.matches(":popover-open")) rail.hidePopover();
  });
}

const card = document.querySelector(".card");
const titleBarTitle = document.querySelector(".title-bar-title");
const fab = document.querySelector(".fab");
const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)");
const PILL_DURATION_MS = 350;
const PILL_EASING = "cubic-bezier(0.42, 1.67, 0.21, 0.9)";
let scroller = document.querySelector(".card-scroller");
let hasUserInteracted = false;
let saveTimer = 0;
let shownPath = location.pathname;
let shownEntryKey = null;
let navigationController = null;
const scrollPositions = new Map();

function createEntryState() {
  return { entryKey: Math.random().toString(36).slice(2) };
}

function pushEntry(url) {
  saveScroll();
  history.pushState(createEntryState(), "", url);
  shownEntryKey = history.state.entryKey;
}

function saveScroll() {
  clearTimeout(saveTimer);
  scrollPositions.set(shownEntryKey, scroller.scrollTop);
  if (history.state?.entryKey !== shownEntryKey) return;
  history.replaceState({ ...history.state, cardScroll: scroller.scrollTop }, "");
}

function findHashTarget(hash) {
  if (hash.length <= 1) return null;
  try {
    return document.getElementById(decodeURIComponent(hash.slice(1)));
  } catch {
    return null;
  }
}

function restoreScroll() {
  const top = scrollPositions.get(shownEntryKey) ?? history.state?.cardScroll;
  if (typeof top === "number") {
    scroller.scrollTop = top;
    return;
  }
  const target = findHashTarget(location.hash);
  if (target) target.scrollIntoView();
  else scroller.scrollTop = 0;
}

function movePill(nextTabs) {
  const tabs = [...rail.querySelectorAll(".rail-tab")];
  const oldTab = tabs.find((tab) => tab.hasAttribute("aria-current"));
  const oldTop = oldTab?.getBoundingClientRect().top;
  railTabs.classList.add("no-transition");
  tabs.forEach((tab, index) => {
    const ariaCurrent = nextTabs[index]?.getAttribute("aria-current");
    if (ariaCurrent) tab.setAttribute("aria-current", ariaCurrent);
    else tab.removeAttribute("aria-current");
  });
  const newTab = tabs.find((tab) => tab.hasAttribute("aria-current"));
  const newTop = newTab?.getBoundingClientRect().top;
  railTabs.classList.remove("no-transition");
  if (!oldTab || !newTab || oldTab === newTab || reducedMotion.matches) return;
  const offset = oldTop - newTop;
  newTab.animate(
    { translate: [`0 ${offset}px`, "0 0"] },
    { duration: PILL_DURATION_MS, easing: PILL_EASING, pseudoElement: "::before" },
  );
}

function showDocument(page) {
  document.title = page.title;
  const description = page.querySelector('meta[name="description"]')?.content;
  document.querySelector('meta[name="description"]')?.setAttribute("content", description ?? "");
  titleBarTitle.textContent = page.querySelector(".title-bar-title").textContent;
  const editUrl = page.querySelector(".fab")?.getAttribute("href");
  if (editUrl) fab.setAttribute("href", editUrl);
  else fab.removeAttribute("href");
  movePill([...page.querySelectorAll(".rail-tab")]);
  card.replaceChildren(...page.querySelector(".card").childNodes);
  scroller = card.querySelector(".card-scroller");
  shownPath = location.pathname;
  if (rail.matches(":popover-open")) rail.hidePopover();
  if (!reducedMotion.matches) {
    for (const child of card.children) {
      child.animate({ opacity: [0, 1] }, { duration: 150, easing: "cubic-bezier(0.2, 0, 0, 1)" });
    }
  }
}

async function showPage(url, { isHistoryStep = false } = {}) {
  navigationController?.abort();
  const controller = new AbortController();
  navigationController = controller;
  let page = null;
  let responseUrl = url;
  try {
    const response = await fetch(url, { signal: controller.signal });
    responseUrl = response.url;
    const isPage = response.ok && response.headers.get("content-type")?.startsWith("text/html");
    if (isPage) page = new DOMParser().parseFromString(await response.text(), "text/html");
  } catch {}
  if (controller.signal.aborted) return;
  if (![".rail", ".title-bar-title", ".card-scroller"].every((selector) => page?.querySelector(selector))) {
    if (isHistoryStep) location.reload();
    else location.assign(url);
    return;
  }
  const hash = isHistoryStep ? "" : new URL(url).hash;
  if (!isHistoryStep) {
    const target = new URL(responseUrl);
    target.hash = "";
    if (target.pathname === location.pathname) history.replaceState(createEntryState(), "", target.href);
    else pushEntry(target.href);
  }
  shownEntryKey = history.state.entryKey;
  const savedTop = scrollPositions.get(shownEntryKey) ?? history.state.cardScroll;
  showDocument(page);
  if (hash) {
    location.replace(hash);
    findHashTarget(hash)?.scrollIntoView();
  } else {
    restoreScroll();
  }
  (card.querySelector(".back-row") ?? scroller).focus({ preventScroll: true });
  const key = shownEntryKey;
  const top = scroller.scrollTop;
  const images = [...scroller.querySelectorAll("img")];
  await Promise.all(images.map((image) => image.decode().catch(() => {})));
  if (navigationController !== controller || scroller.scrollTop !== top) return;
  if (!hash && shownEntryKey !== key) return;
  if (typeof savedTop === "number" && !hash) scroller.scrollTop = savedTop;
  else findHashTarget(location.hash)?.scrollIntoView();
}

function findDocsUrl(link) {
  if (!link || link.target || link.hasAttribute("download")) return null;
  const url = new URL(link.href);
  if (url.origin !== location.origin || !url.pathname.startsWith(docsPath)) return null;
  return url;
}

if (scroller) {
  history.scrollRestoration = "manual";
  if (!history.state?.entryKey) history.replaceState({ ...history.state, ...createEntryState() }, "");
  shownEntryKey = history.state.entryKey;
  restoreScroll();
  for (const type of ["wheel", "touchstart", "keydown", "mousedown"]) {
    addEventListener(type, () => (hasUserInteracted = true), { once: true, passive: true });
  }
  addEventListener("load", () => {
    if (!hasUserInteracted) restoreScroll();
  });
  addEventListener("pagehide", saveScroll);
  addEventListener("popstate", () => {
    if (history.state?.entryKey) {
      saveScroll();
    } else {
      clearTimeout(saveTimer);
      history.replaceState({ ...history.state, ...createEntryState() }, "");
    }
    if (location.pathname === shownPath) {
      navigationController?.abort();
      shownEntryKey = history.state.entryKey;
      restoreScroll();
      return;
    }
    showPage(location.href, { isHistoryStep: true });
  });
  card.addEventListener(
    "scroll",
    () => {
      clearTimeout(saveTimer);
      saveTimer = setTimeout(saveScroll, 150);
    },
    { capture: true, passive: true },
  );
}

if (rail) {
  document.addEventListener("click", (event) => {
    if (event.defaultPrevented || event.button !== 0) return;
    if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
    const url = findDocsUrl(event.target.closest("a[href]"));
    if (!url) return;
    navigationController?.abort();
    if (url.pathname !== shownPath) {
      event.preventDefault();
      showPage(url.href);
      return;
    }
    if (url.hash) {
      saveScroll();
      return;
    }
    event.preventDefault();
    if (location.href !== url.href) pushEntry(url.href);
    if (rail.matches(":popover-open")) rail.hidePopover();
    scroller.scrollTop = 0;
  });
}

const searchForm = document.querySelector(".rail-search");
const searchInput = document.querySelector("#search");
const searchResults = document.querySelector("#search-results");
let sections = null;
let hits = [];

async function loadSections() {
  const [pages, headingLists] = await Promise.all(
    [searchForm.dataset.index, searchForm.dataset.headings].map((url) => fetch(url).then((response) => response.json())),
  );
  const headingsByUrl = new Map(headingLists.map((entry) => [entry.url, entry]));
  const decoder = document.createElement("textarea");
  const pageSections = [];
  for (const page of pages) {
    const entry = headingsByUrl.get(page.url);
    if (!entry || !page.body) continue;
    const queue = [...entry.headings];
    let lastSection = { url: page.url, title: page.title, trail: entry.group, text: [] };
    pageSections.push(lastSection);
    decoder.innerHTML = page.body;
    for (const line of decoder.value.split("\n")) {
      if (queue.length && line.trim() === queue[0].title) {
        const heading = queue.shift();
        lastSection = { url: `${page.url}#${heading.id}`, title: heading.title, trail: page.title, text: [] };
        pageSections.push(lastSection);
        continue;
      }
      lastSection.text.push(line);
    }
  }
  return pageSections.map((section) => ({ ...section, text: section.text.join(" ").toLowerCase() }));
}

function rank(section, terms, query) {
  const title = section.title.toLowerCase();
  const trail = section.trail.toLowerCase();
  let score = title.includes(query) ? 20 : 0;
  for (const term of terms) {
    if (title.includes(term)) score += 10;
    else if (trail.includes(term)) score += 4;
    else if (section.text.includes(term)) score += 1;
    else return 0;
  }
  return score;
}

function showResults(query) {
  if (!sections) return;
  const isSearching = query.trim() !== "";
  railTabs.hidden = isSearching;
  searchResults.hidden = !isSearching;
  searchResults.replaceChildren();
  hits = [];
  if (!isSearching) return;
  const normalizedQuery = query.trim().toLowerCase();
  const terms = normalizedQuery.split(/\s+/);
  hits = sections
    .map((section, index) => ({ section, index, score: rank(section, terms, normalizedQuery) }))
    .filter((hit) => hit.score > 0)
    .sort((a, b) => b.score - a.score || a.index - b.index)
    .slice(0, RESULT_LIMIT)
    .map((hit) => hit.section);
  if (!hits.length) {
    const emptyState = document.createElement("p");
    emptyState.className = "search-empty-state";
    emptyState.textContent = "No pages found";
    searchResults.append(emptyState);
    return;
  }
  for (const hit of hits) {
    const link = document.createElement("a");
    link.className = "search-result";
    link.href = hit.url;
    const title = document.createElement("span");
    title.className = "search-result-title";
    title.textContent = hit.title;
    link.append(title);
    if (hit.trail) {
      const trail = document.createElement("span");
      trail.className = "search-result-trail";
      trail.textContent = hit.trail;
      link.append(trail);
    }
    searchResults.append(link);
  }
}

function openResult(url) {
  const target = new URL(url);
  navigationController?.abort();
  if (target.pathname !== shownPath) {
    showPage(url);
    return;
  }
  if (rail.matches(":popover-open")) rail.hidePopover();
  if (location.href === target.href) {
    const heading = findHashTarget(target.hash);
    if (heading) heading.scrollIntoView();
    else scroller.scrollTop = 0;
  } else if (target.hash) {
    saveScroll();
    location.assign(target.href);
  } else {
    pushEntry(target.href);
    scroller.scrollTop = 0;
  }
}

if (searchForm) {
  searchInput.addEventListener("focus", async () => {
    sections ??= await loadSections().catch(() => null);
    showResults(searchInput.value);
  });
  searchInput.addEventListener("input", () => showResults(searchInput.value));
  searchInput.addEventListener("keydown", (event) => {
    if (event.key !== "Escape") return;
    searchInput.value = "";
    showResults("");
  });
  searchForm.addEventListener("submit", (event) => {
    event.preventDefault();
    if (hits.length) openResult(hits[0].url);
  });
  searchResults.addEventListener("click", (event) => {
    const link = event.target.closest(".search-result");
    if (!link || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    openResult(link.href);
  });
  addEventListener("keydown", (event) => {
    const isPrintable = event.key.length === 1 && event.key.trim() !== "";
    const hasAlt = event.altKey && !event.getModifierState("AltGraph");
    if (!isPrintable || event.ctrlKey || event.metaKey || hasAlt) return;
    if (event.target.closest("input, textarea, select, [contenteditable]")) return;
    if (narrowWindow.matches) rail.showPopover();
    else if (root.dataset.rail === "collapsed") showRail("expanded");
    searchInput.focus();
  });
}
