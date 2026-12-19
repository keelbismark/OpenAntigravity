"use strict";

const RELEASES = "https://github.com/keelbismark/OpenAntigravity/releases/";
const COMMANDS = {
  linux_tui: "curl -fsSL https://raw.githubusercontent.com/keelbismark/OpenAntigravity/main/tui.sh | sh",
  win_tui: "irm https://raw.githubusercontent.com/keelbismark/OpenAntigravity/main/tui.ps1 | iex",
  appimage: "chmod +x OpenAntigravity-x86_64.AppImage && ./OpenAntigravity-x86_64.AppImage",
  cli_status: "open_antigravity --status --json",
};

const NODE_INFO = {
  ide: {
    kicker: "NODE / IDE & CLI",
    body: "Локальный патч переключает обращения Language Server и CLI к моделям на шлюз, сохраняя резервные копии оригинальных файлов.",
  },
  gate: {
    kicker: "GATE / 127.65.71.1:443",
    body: "Локальный loopback-шлюз принимает только целевые домены AI-моделей Google. Состояние роли удерживает один владелец (door.json).",
  },
  proxy: {
    kicker: "UPSTREAM / MULTI-PROXY RACING",
    body: "Указанные вами HTTP/SOCKS5-узлы соревнуются по задержке (RTT). При сбое маршрут автоматически переключается на живой резерв.",
  },
  google: {
    kicker: "DEST / GOOGLE AI API",
    body: "Запрос приходит в сервис Google через выбранный вами сервер, а живая активность и коды ответов видны в инспекторе.",
  },
  direct: {
    kicker: "BYPASS / SYSTEM DIRECT",
    body: "Браузер, git, терминал и системные обновления идут напрямую через вашего провайдера без участия локального шлюза.",
  },
};

const reducedMotion = () =>
  window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches;

function detectPlatform() {
  const ua = `${navigator.userAgent || ""} ${navigator.platform || ""}`.toLowerCase();
  if (ua.includes("linux") || ua.includes("x11") || ua.includes("steamos")) {
    return "linux";
  }
  return "windows";
}

function highlightRecommendedBuild() {
  const platform = detectPlatform();
  const cards = document.querySelectorAll(".dl-card[data-platform]");
  let marked = false;
  cards.forEach((card) => {
    const match = card.dataset.platform === platform && !marked;
    card.classList.toggle("is-recommended", match);
    if (match) marked = true;
  });
  const label = document.getElementById("hero-cta-label");
  if (label) {
    label.textContent = platform === "linux" ? "Скачать для Linux" : "Скачать для Windows";
  }
}

/* Interactive route node selector */
function setupRouteSchematic() {
  const tabs = Array.from(document.querySelectorAll("[data-node]"));
  const visuals = Array.from(document.querySelectorAll("[data-node-visual]"));
  const kicker = document.getElementById("readout-kicker");
  const body = document.getElementById("readout-body");

  function selectNode(id) {
    const info = NODE_INFO[id];
    if (!info) return;
    tabs.forEach((tab) => {
      tab.setAttribute("aria-selected", String(tab.dataset.node === id));
    });
    visuals.forEach((node) => {
      node.classList.toggle("is-selected", node.dataset.nodeVisual === id);
    });
    kicker.textContent = info.kicker;
    body.textContent = info.body;
  }

  tabs.forEach((tab, idx) => {
    tab.addEventListener("click", () => selectNode(tab.dataset.node));
    tab.addEventListener("keydown", (event) => {
      if (event.key !== "ArrowRight" && event.key !== "ArrowLeft") return;
      event.preventDefault();
      const next = event.key === "ArrowRight"
        ? (idx + 1) % tabs.length
        : (idx - 1 + tabs.length) % tabs.length;
      tabs[next].focus();
      selectNode(tabs[next].dataset.node);
    });
  });

  visuals.forEach((node) => {
    node.addEventListener("click", () => selectNode(node.dataset.nodeVisual));
  });

  const scanBtn = document.getElementById("scan-btn");
  const svg = document.querySelector(".route-svg");
  const scanBadge = document.getElementById("scan-status");
  const scanText = document.getElementById("scan-status-text");
  let timers = [];

  function clearTimers() {
    timers.forEach((id) => clearTimeout(id));
    timers = [];
  }

  scanBtn.addEventListener("click", () => {
    clearTimers();
    const aiSequence = ["ide", "gate", "proxy", "google"];
    visuals.forEach((n) => n.classList.remove("is-hit"));
    svg.classList.remove("is-scanning", "is-lit");

    if (reducedMotion()) {
      svg.classList.add("is-lit");
      aiSequence.forEach((id) => {
        const node = document.querySelector(`[data-node-visual="${id}"]`);
        if (node) node.classList.add("is-hit");
      });
      selectNode("google");
      scanText.textContent = "маршрут проверен";
      return;
    }

    // Force reflow so repeat clicks restart the sweep deterministically.
    void svg.getBoundingClientRect();
    svg.classList.add("is-scanning");
    scanBadge.classList.add("is-scanning");
    scanText.textContent = "проверка…";

    aiSequence.forEach((id, i) => {
      const t = setTimeout(() => {
        const node = document.querySelector(`[data-node-visual="${id}"]`);
        if (node) node.classList.add("is-hit");
        selectNode(id);
      }, i * 260);
      timers.push(t);
    });

    timers.push(
      setTimeout(() => {
        svg.classList.remove("is-scanning");
        svg.classList.add("is-lit");
        scanBadge.classList.remove("is-scanning");
        scanText.textContent = "маршрут активен";
      }, 1180)
    );
  });
}

/* Segmented header dock synced to section reading line */
function setupScrollDock() {
  const dock = document.querySelector("[data-scroll-dock]");
  if (!dock) return;
  const links = Array.from(dock.querySelectorAll('a[href^="#"]'));
  const targets = links
    .map((link) => ({ link, el: document.querySelector(link.getAttribute("href")) }))
    .filter((item) => item.el);

  let ticking = false;
  function updateActive() {
    ticking = false;
    const probeY = window.scrollY + 140;
    let current = targets[0];
    for (const item of targets) {
      if (item.el.offsetTop <= probeY) current = item;
    }
    links.forEach((link) => {
      if (current && link === current.link) {
        link.setAttribute("aria-current", "location");
      } else {
        link.removeAttribute("aria-current");
      }
    });
  }

  window.addEventListener("scroll", () => {
    if (!ticking) {
      ticking = true;
      requestAnimationFrame(updateActive);
    }
  }, { passive: true });
}

/* Gradient-border flashlight across the 2x2 download grid */
function setupFlashlightGrid() {
  if (reducedMotion()) return;
  const coarse = window.matchMedia && window.matchMedia("(pointer: coarse)").matches;
  if (coarse) return;

  const cards = Array.from(document.querySelectorAll("[data-flash-card]"));
  if (!cards.length) return;

  const RADIUS = 240;
  let pointer = null;
  let rafId = 0;

  function render() {
    rafId = 0;
    if (!pointer) {
      cards.forEach((c) => c.classList.remove("is-lit"));
      return;
    }
    // Read all rectangles before writing styles to avoid layout thrashing.
    const rects = cards.map((card) => card.getBoundingClientRect());
    cards.forEach((card, i) => {
      const r = rects[i];
      const x = pointer.x - r.left;
      const y = pointer.y - r.top;
      const dx = Math.max(0, -x, x - r.width);
      const dy = Math.max(0, -y, y - r.height);
      const lit = Math.hypot(dx, dy) < RADIUS;
      card.classList.toggle("is-lit", lit);
      if (lit) {
        card.style.setProperty("--px", `${x}px`);
        card.style.setProperty("--py", `${y}px`);
      }
    });
  }

  function schedule() {
    if (!rafId) rafId = requestAnimationFrame(render);
  }

  document.addEventListener("pointermove", (event) => {
    if (event.pointerType === "touch") return;
    pointer = { x: event.clientX, y: event.clientY };
    schedule();
  }, { passive: true });

  document.addEventListener("pointerleave", () => {
    pointer = null;
    schedule();
  });
  window.addEventListener("blur", () => {
    pointer = null;
    schedule();
  });
  window.addEventListener("scroll", () => {
    if (pointer) schedule();
  }, { passive: true });
}

/* Terminal command switcher and clipboard copy */
function setupTerminal() {
  const commandText = document.getElementById("cmd-text");
  const copyStatus = document.getElementById("copy-status");
  let commandRevision = 0;

  document.querySelectorAll("[data-command]").forEach((button) => {
    button.addEventListener("click", () => {
      commandRevision++;
      document.querySelectorAll("[data-command]").forEach((item) => {
        item.setAttribute("aria-pressed", String(item === button));
      });
      const cmd = COMMANDS[button.dataset.command];
      if (cmd) commandText.textContent = cmd;
      copyStatus.textContent = "";
    });
  });

  document.getElementById("copy-btn").addEventListener("click", async () => {
    const revision = commandRevision;
    const text = commandText.textContent;
    try {
      await navigator.clipboard.writeText(text);
      if (revision === commandRevision) copyStatus.textContent = "Команда скопирована";
    } catch {
      if (revision !== commandRevision) return;
      const selection = window.getSelection();
      const range = document.createRange();
      range.selectNodeContents(commandText);
      selection.removeAllRanges();
      selection.addRange(range);
      copyStatus.textContent = "Выделено — скопируйте вручную";
    }
  });
}

/* Release feed & SHA-256 verification badges */
async function fetchJson(url) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 6000);
  try {
    const response = await fetch(url, { signal: controller.signal });
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    return await response.json();
  } finally {
    clearTimeout(timer);
  }
}

function safeReleaseUrl(value) {
  if (typeof value !== "string" || !value.startsWith(RELEASES)) return null;
  try {
    const url = new URL(value);
    return url.protocol === "https:" && url.origin === "https://github.com"
      && !url.username && !url.password ? url.href : null;
  } catch {
    return null;
  }
}

function bindShaButton(id, hash, label) {
  const btn = document.getElementById(id);
  const shaStatus = document.getElementById("sha-status");
  if (!btn || typeof hash !== "string" || !/^[a-f0-9]{64}$/i.test(hash)) return;
  const val = btn.querySelector(".sha-val");
  if (val) val.textContent = `${hash.slice(0, 8)}…${hash.slice(-8)}`;
  btn.title = `SHA-256 (${label}): ${hash} — нажмите, чтобы скопировать`;
  btn.hidden = false;
  btn.onclick = async () => {
    try {
      await navigator.clipboard.writeText(hash);
      shaStatus.textContent = `SHA-256 для ${label} скопирован`;
    } catch {
      shaStatus.textContent = hash;
    }
  };
}

function applyRelease(data) {
  if (typeof data.version !== "string" || !/^v?\d+\.\d+\.\d+$/.test(data.version)) {
    throw new Error("Invalid release version");
  }
  const version = `v${data.version.replace(/^v/, "")}`;
  const links = {
    "dl-win-setup": data.url_windows_setup,
    "dl-win-portable": data.url_windows_portable || data.url_windows,
    "dl-appimage": data.url_appimage,
    "dl-linux": data.url_linux,
  };
  for (const [id, value] of Object.entries(links)) {
    const url = safeReleaseUrl(value);
    const el = document.getElementById(id);
    if (url && el) el.href = url;
  }

  bindShaButton("sha-windows", data.sha256_windows, "Windows Portable");
  bindShaButton("sha-appimage", data.sha256_appimage, "AppImage");
  bindShaButton("sha-linux", data.sha256_linux, "Linux Portable");

  const label = document.getElementById("release-version");
  label.textContent = `Релиз ${version} ↗`;
  label.href = safeReleaseUrl(data.page) || `${RELEASES}latest`;

  const chip = document.getElementById("release-version-chip");
  if (chip) chip.textContent = version;

  document.title = `Open Antigravity ${version} — сетевой шлюз для Google Antigravity`;
}

async function syncRelease() {
  const stateEl = document.getElementById("feed-state");
  try {
    applyRelease(await fetchJson("version.json"));
    if (stateEl) stateEl.textContent = "Актуальные ссылки и SHA-256";
    return;
  } catch (error) {
    console.info("Local release feed unavailable; trying GitHub.", error.message);
  }
  try {
    const release = await fetchJson("https://api.github.com/repos/keelbismark/OpenAntigravity/releases/latest");
    const assets = Array.isArray(release.assets) ? release.assets : [];
    const find = (pattern) => assets.find((asset) => pattern.test(asset.name))?.browser_download_url;
    applyRelease({
      version: release.tag_name,
      page: release.html_url,
      url_windows_setup: find(/setup.*\.exe$/i),
      url_windows_portable: find(/portable.*\.zip$/i),
      url_appimage: find(/\.AppImage$/i),
      url_linux: find(/\.tar\.gz$/i),
    });
    if (stateEl) stateEl.textContent = "Обновлено через GitHub API";
  } catch (error) {
    if (stateEl) {
      stateEl.textContent = "Офлайн-режим: показаны прямые ссылки на Releases";
      stateEl.classList.add("is-warn");
    }
    console.info("Release sync unavailable; keeping GitHub Releases links.", error.message);
  }
}

highlightRecommendedBuild();
setupRouteSchematic();
setupScrollDock();
setupFlashlightGrid();
setupTerminal();
syncRelease();
