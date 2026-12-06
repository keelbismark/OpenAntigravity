"use strict";

const RELEASES = "https://github.com/keelbismark/OpenAntigravity/releases/";
const COMMANDS = {
  linux_tui: "curl -fsSL https://raw.githubusercontent.com/keelbismark/OpenAntigravity/main/tui.sh | sh",
  win_tui: "irm https://raw.githubusercontent.com/keelbismark/OpenAntigravity/main/tui.ps1 | iex",
  appimage: "chmod +x OpenAntigravity-x86_64.AppImage && ./OpenAntigravity-x86_64.AppImage",
};

const commandText = document.getElementById("cmd-text");
const copyStatus = document.getElementById("copy-status");
let commandRevision = 0;
document.querySelectorAll("[data-command]").forEach((button) => {
  button.addEventListener("click", () => {
    commandRevision++;
    document.querySelectorAll("[data-command]").forEach((item) => {
      item.setAttribute("aria-pressed", String(item === button));
    });
    commandText.textContent = COMMANDS[button.dataset.command];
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
    copyStatus.textContent = "Выделено — скопируйте текст вручную";
  }
});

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
    if (url) document.getElementById(id).href = url;
  }
  const label = document.getElementById("release-version");
  label.textContent = `Релиз ${version} ↗`;
  label.href = safeReleaseUrl(data.page) || `${RELEASES}latest`;
  document.title = `Open Antigravity ${version} — подключение под вашим контролем`;
}

async function syncRelease() {
  // The release workflow publishes this feed alongside the page.
  // It works without a third-party API request or GitHub's anonymous rate limit.
  try {
    applyRelease(await fetchJson("version.json"));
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
  } catch (error) {
    // The server-rendered links remain usable without either data source.
    console.info("Release sync unavailable; keeping GitHub Releases links.", error.message);
  }
}

syncRelease();
